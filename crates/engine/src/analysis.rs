//! 抠像与防抖：先逐帧分析素材，结果存在引擎目录里，合成时读取。同一时间只进行一项分析

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use concat_core::Halt;
use concat_doc::model::{CutoutMode, Subject};
use concat_export::ExportClip;
use concat_host::cutout::{AnalyseRequest, Cutouts, Progress};
use concat_host::stabilize::{StabilizeRequest, Stabilizers};
use concat_vision::models::ModelId;
use concat_vision::stabilize::Settings;
use shotpoet_editor::{Fx, SourceKind};

use crate::error::{Error, Result};
use crate::scene::{Scene, Source};
use crate::{Engine, engine};

/// 分析结果没有再用到时保留的时间
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

pub(crate) struct Analysis {
    cutouts: Cutouts,
    stabilizers: Stabilizers,
    turn: Mutex<()>,
}

/// 正在进行的步骤与完成的比例
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// 首次使用时下载模型
    Fetching(f64),
    Analysing(f64),
}

/// 抠像模型的下载大小（字节）：人物与物体
pub fn model_sizes() -> [u64; 2] {
    [ModelId::Person, ModelId::Object].map(|id| id.spec().bytes)
}

/// 一个素材文件要做的分析
#[derive(Clone)]
pub(crate) enum Task {
    Cutout(AnalyseRequest),
    Stabilize(StabilizeRequest),
}

impl Task {
    fn missing(&self) -> bool {
        match self {
            Task::Cutout(request) => Cutouts::outstanding(request) > 0,
            Task::Stabilize(request) => !Stabilizers::outstanding(request).is_empty(),
        }
    }

    fn identity(&self) -> String {
        match self {
            Task::Cutout(request) => format!("{}|{:?}|{:?}", request.media_path, request.subject, request.ranges),
            Task::Stabilize(request) => format!("{}|{:?}", request.media_path, request.ranges),
        }
    }

    /// 上次分析到一半时程序异常退出
    fn tripped(&self) -> bool {
        match self {
            Task::Cutout(request) => Cutouts::tripped(request),
            Task::Stabilize(request) => Stabilizers::tripped(request),
        }
    }
}

impl Analysis {
    pub(crate) fn new(engine_dir: &std::path::Path) -> Analysis {
        for kind in ["masks", "stabilize"] {
            for entry in std::fs::read_dir(engine_dir.join("cache").join(kind)).into_iter().flatten().flatten() {
                let old = entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|time| time.elapsed().is_ok_and(|age| age > KEEP));

                if old {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }

        Analysis { cutouts: Cutouts::new(engine_dir), stabilizers: Stabilizers::new(), turn: Mutex::default() }
    }

    fn run(&self, task: &Task, cancel: &AtomicBool, progress: &mut dyn FnMut(Step)) -> std::result::Result<(), Halt> {
        let stopped = || cancel.load(Ordering::Relaxed);

        match task {
            Task::Cutout(request) => self.cutouts.analyse(request, &mut |step| {
                if stopped() {
                    self.cutouts.cancel();
                }

                progress(match step {
                    Progress::Fetching { received, total } => Step::Fetching(received as f64 / total.max(1) as f64),
                    Progress::Analysing(share) => Step::Analysing(f64::from(share)),
                });
            })?,
            Task::Stabilize(request) => self.stabilizers.analyse(request, &mut |share| {
                if stopped() {
                    self.stabilizers.cancel();
                }

                progress(Step::Analysing(f64::from(share)));
            })?,
        };

        Ok(())
    }
}

/// 给片段加上抠像与防抖，返回需要的分析
pub(crate) fn apply(engine: &Engine, clip: &mut ExportClip, fx: &Fx, source: &Source) -> Vec<Task> {
    let mut tasks = Vec::new();
    let still = source.info.kind == SourceKind::Image;
    let end = clip.source_start + clip.duration * clip.speed;

    if let Some(cutout) = &fx.cutout {
        let subject = match cutout.subject.as_str() {
            "person" => Subject::Person,
            "object" => Subject::Object,
            _ => Subject::Auto,
        };

        clip.mask_dir = concat_vision::mask_dir(&engine.root, &clip.path, &subject).to_string_lossy().into_owned();
        clip.cutout = Some(concat_doc::model::Cutout {
            mode: CutoutMode::Auto,
            subject: subject.clone(),
            feather: cutout.feather.clamp(0.0, 1.0),
            strokes: Vec::new(),
        });
        tasks.push(Task::Cutout(AnalyseRequest {
            project: engine.root.clone(),
            media_path: clip.path.clone(),
            media_size: (source.info.width, source.info.height),
            still,
            subject,
            ranges: vec![(clip.source_start, end)],
        }));
    }

    if let Some(stabilize) = fx.stabilize.as_ref().filter(|_| !still) {
        // 片段两侧各多读一段，两端的平滑才知道镜头的去向
        let margin = (1.5 * clip.speed.max(1.0)).min(10.0);

        clip.motion_dir = concat_vision::stabilize::motion_dir(&engine.root, &clip.path).to_string_lossy().into_owned();
        clip.stabilize = Some(Settings {
            smoothness: stabilize.strength.clamp(0.0, 1.0),
            max_zoom: stabilize.zoom.clamp(1.0, 2.0),
            tripod: false,
            keep_rotation: false,
        });
        tasks.push(Task::Stabilize(StabilizeRequest {
            project: engine.root.clone(),
            media_path: clip.path.clone(),
            media_size: Some((source.info.width, source.info.height)),
            ranges: vec![((clip.source_start - margin).max(0.0), end + margin)],
        }));
    }

    tasks
}

/// 场景里还没有完成的抠像与防抖分析
pub struct Preparation {
    tasks: Vec<Task>,
    /// 素材与分析内容的标识，内容相同时不变
    pub key: u64,
    /// 其中有上次分析时程序异常退出的，不应自动重试
    pub tripped: bool,
}

impl Preparation {
    /// 完成分析，已有的结果直接使用。耗时，放在后台线程
    pub fn run(&self, cancel: &AtomicBool, mut progress: impl FnMut(Step)) -> Result<()> {
        let analysis = &engine()?.analysis;
        let _turn = analysis.turn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        for task in self.tasks.iter().filter(|task| task.missing()) {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }

            analysis.run(task, cancel, &mut progress)?;
        }

        Ok(())
    }
}

impl Scene {
    /// 渲染前需要的分析，都已完成时为 `None`
    pub fn preparation(&self) -> Option<Preparation> {
        let tasks: Vec<Task> = self.tasks.iter().filter(|task| task.missing()).cloned().collect();

        if tasks.is_empty() {
            return None;
        }

        let mut hasher = DefaultHasher::new();

        tasks.iter().for_each(|task| task.identity().hash(&mut hasher));

        Some(Preparation { key: hasher.finish(), tripped: tasks.iter().any(Task::tripped), tasks })
    }
}
