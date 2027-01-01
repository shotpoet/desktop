//! 剪辑预览：剪辑引擎按时间线合成画面与声音，画面转成图片显示；
//! 控制条为当前时间与总时长、播放键、实际大小与全屏；选中的画面或文字有描边框，可拖动移动、缩放与旋转

use std::{
    cell::Cell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::StreamExt as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::RgbaImage;
use shotpoet_editor::{Item, Keyframe, SourceInfo, SourceKind, Timeline, TrackKind, Transform, layout_timeline, transform_at};
use shotpoet_engine::{Picture, Preparation, Preview, Scene, Source, Step};
use shotpoet_player::probe;
use smallvec::smallvec;

use crate::i18n::t;
use crate::store::{Analysis, AppStore, Material, PreviewEvent, PreviewState, has_generated, material_of};
use crate::theme::{ThemeExt, Typography};
use crate::ui::{ai_label, icon};

/// 画布长边的档位：按显示尺寸选最接近的一档，显示尺寸变化不大时不重新打开预览
const TIERS: [u32; 3] = [640, 960, 1280];
/// 拖动画面时离中线这么近（像素）吸附到中线
const CENTER_SNAP: f64 = 6.0;
/// 旋转离 0°、90°、180° 这么近（度）吸附
const ANGLE_SNAP: f64 = 4.0;
/// 预览的帧率
const FPS: u32 = 30;
/// 一个轮询周期
const POLL: Duration = Duration::from_millis(16);

/// 预览向外发出的事件：选中、改动后的时间线、双击文字
#[derive(Clone, Debug)]
pub enum PreviewViewEvent {
    /// 点击画面选中最上层的片段，点空白处为 `None`
    Select(Option<String>),
    /// 拖动画面改了选中片段的参数；同一次拖动的 `tag` 相同，撤销时并为一步
    Change { timeline: Timeline, tag: String },
    /// 双击选中的文字片段：聚焦属性面板的文字输入
    EditText,
}

impl EventEmitter<PreviewViewEvent> for PreviewView {}

/// 能被点选与拖动的画面层：视频、图片与文字
#[derive(Clone)]
struct Visual {
    track: usize,
    start: f64,
    length: f64,
    /// 裁剪后的素材或文字图片的像素尺寸
    width: f64,
    height: f64,
    text: bool,
    /// 图片缓推缓拉的起止缩放
    zoom: (f64, f64),
    item: Item,
}

struct Engine {
    id: u64,
    preview: Arc<Preview>,
    canvas: (u32, u32),
    visuals: Arc<Vec<Visual>>,
}

struct Built {
    preview: Preview,
    visuals: Vec<Visual>,
    preparation: Option<Preparation>,
}

/// 把时间线与各片段的本机文件做成预览与可点选的画面层；没有可播放的内容时报错
fn build(
    timeline: &Timeline,
    files: &HashMap<String, PathBuf>,
    canvas: (u32, u32),
    volume: f32,
    muted: bool,
    placeholder: &str,
) -> Result<Built, String> {
    let mut sources: HashMap<String, Source> = HashMap::new();

    for item in timeline.tracks.iter().flat_map(|track| &track.items).filter(|item| item.has_source()) {
        let Some(path) = files.get(&item.key) else { continue };
        let Ok(info) = probe(&shotpoet_player::Source::path(path)) else { continue };
        let kind = if info.is_image {
            SourceKind::Image
        } else if info.has_video {
            SourceKind::Video
        } else {
            SourceKind::Audio
        };

        sources.insert(
            item.key.clone(),
            Source {
                path: path.clone(),
                info: SourceInfo {
                    kind,
                    src: path.to_string_lossy().into_owned(),
                    duration: info.duration,
                    width: info.width,
                    height: info.height,
                },
                has_audio: info.has_audio,
            },
        );
    }

    let layout = layout_timeline(timeline, |item| sources.get(&item.key).map(|source| &source.info));
    let scene = Scene::new(timeline, &sources, canvas, FPS, placeholder).map_err(|error| error.to_string())?;

    if scene.duration <= 0.0 {
        return Err("the timeline is empty".to_owned());
    }

    let preparation = scene.preparation();
    let sizes = scene.text_sizes.clone();
    let preview = Preview::open(scene, volume, muted).map_err(|error| error.to_string())?;
    let mut visuals = Vec::new();

    for (index, track) in timeline.tracks.iter().enumerate() {
        if track.kind == TrackKind::Audio || track.hidden == Some(true) {
            continue;
        }

        for item in &track.items {
            let Some(place) = layout.placements.get(&item.key) else { continue };
            let mut zoom = (1.0, 1.0);
            let (width, height, text) = if track.kind == TrackKind::Text {
                let Some(size) = sizes.get(&item.key) else { continue };

                (f64::from(size.0), f64::from(size.1), true)
            } else {
                match sources.get(&item.key).map(|source| &source.info) {
                    Some(info) if info.kind != SourceKind::Audio => {
                        let crop = item.crop.unwrap_or_default();

                        if info.kind == SourceKind::Image {
                            zoom = item.zoom_range();
                        }

                        (
                            (f64::from(info.width) * (1.0 - crop.left - crop.right)).max(1.0),
                            (f64::from(info.height) * (1.0 - crop.top - crop.bottom)).max(1.0),
                            false,
                        )
                    }
                    _ => continue,
                }
            };

            visuals.push(Visual { track: index, start: place.start, length: place.length, width, height, text, zoom, item: item.clone() });
        }
    }

    Ok(Built { preview, visuals, preparation })
}

/// 把一帧转成 GPUI 能显示的图片（BGRA）
fn render(picture: &Picture) -> Option<Arc<RenderImage>> {
    let mut data = (*picture.data).clone();

    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    let image = RgbaImage::from_raw(picture.width, picture.height, data)?;

    Some(Arc::new(RenderImage::new(smallvec![image::Frame::new(image)])))
}

/// 分辨率档位的短边像素：`720p` 为 720，`2K` 为 1440，`4K` 为 2160，认不出时为 1080
fn short_edge(resolution: &str) -> f32 {
    match resolution {
        "2K" => 1440.0,
        "4K" => 2160.0,
        other => other.trim_end_matches(['p', 'P']).parse().unwrap_or(1080.0),
    }
}

/// `mm:ss`
pub fn duration_label(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;

    format!("{:02}:{:02}", total / 60, total % 60)
}

/// 一层在预览框里的位置与尺寸（像素）
#[derive(Clone, Copy)]
struct Placed {
    cx: f64,
    cy: f64,
    width: f64,
    height: f64,
    rotation: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Move,
    Scale,
    Rotate,
}

struct Gesture {
    key: String,
    mode: Mode,
    tag: String,
    started: bool,
    origin: Point<Pixels>,
    center: Point<f64>,
    base: Transform,
    start_distance: f64,
    start_angle: f64,
    /// 选中片段起点在时间线上的位置
    start: f64,
}

/// 正在进行的分析，丢弃时停下
struct Job {
    key: u64,
    stop: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct PreviewView {
    store: Entity<AppStore>,
    timeline: Timeline,
    /// 剪辑方案的时间线；播放成片版本时 `timeline` 换成这个版本的单个片段
    base: Timeline,
    version: Option<String>,
    ratio: f64,
    resolution: String,
    engine: Option<Engine>,
    sources_revision: u64,
    sources: Vec<Option<Material>>,
    loading: bool,
    serial: u64,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    state: PreviewState,
    actual: bool,
    fullscreen: bool,
    /// 在画布节点内播放，画面铺满节点，控件为播放、进度与静音
    compact: bool,
    selected: Option<String>,
    guides: (bool, bool),
    drag: Option<Gesture>,
    /// 画面区域与画面框在窗口里的位置，由绘制时写入
    frame_bounds: Rc<Cell<Bounds<Pixels>>>,
    last_area: Size<Pixels>,
    /// 播放前的位置与是否在播放，重新打开预览后恢复
    resume: Option<(f64, bool)>,
    /// 拖动画面时重新打开预览的节流
    reload_pending: bool,
    /// 当前时间线还没有完成的抠像与防抖分析
    preparation: Option<Arc<Preparation>>,
    job: Option<Job>,
    /// 分析失败的内容，相同时等用户重试
    failed: Option<u64>,
}

impl PreviewView {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&store, |this, _, event: &PreviewEvent, cx| this.command(event, cx)).detach();
        // 工作台读到后素材才能解析，导出完成后资源库也会变化
        cx.observe(&store, |this, _, cx| this.on_store(cx)).detach();

        Self {
            store,
            timeline: Timeline::default(),
            base: Timeline::default(),
            version: None,
            ratio: 16.0 / 9.0,
            resolution: "1080p".to_owned(),
            engine: None,
            sources_revision: 0,
            sources: Vec::new(),
            loading: false,
            serial: 0,
            image: None,
            stale: Vec::new(),
            state: PreviewState::default(),
            actual: false,
            fullscreen: false,
            compact: false,
            selected: None,
            guides: (false, false),
            drag: None,
            frame_bounds: Rc::new(Cell::new(Bounds::default())),
            last_area: Size::default(),
            resume: None,
            reload_pending: false,
            preparation: None,
            job: None,
            failed: None,
        }
    }

    /// 预览的时间线与画幅；内容没有变化时不重新打开预览
    pub fn set_timeline(&mut self, timeline: &Timeline, ratio: f64, resolution: &str, cx: &mut Context<Self>) {
        let ratio = if ratio.is_finite() && ratio > 0.0 { ratio } else { 1.0 };

        self.resolution = resolution.to_owned();

        if self.version.is_some() {
            self.base = timeline.clone();
            self.ratio = ratio;

            return;
        }

        self.base = timeline.clone();

        if &self.timeline == timeline
            && (self.ratio - ratio).abs() < 1e-9
            && (self.engine.is_some() || self.loading || self.timeline.tracks.is_empty())
        {
            return;
        }

        let rebuild = &self.timeline != timeline || (self.ratio - ratio).abs() >= 1e-9;

        self.timeline = timeline.clone();
        self.ratio = ratio;

        if rebuild {
            self.reload(cx);
        }
    }

    /// 播放成片版本（资源库里的文件名），`None` 回到剪辑方案的预览
    /// `position` 为切换后开始的位置：成片从头，回到剪辑方案时取播放头
    pub fn set_version(&mut self, upload: Option<String>, position: f64, cx: &mut Context<Self>) {
        if self.version == upload {
            return;
        }

        self.resume = Some((position, false));
        self.selected = None;
        self.timeline = match &upload {
            Some(id) => Timeline {
                ratio: self.base.ratio.clone(),
                tracks: vec![shotpoet_editor::Track {
                    key: "version".into(),
                    kind: TrackKind::Video,
                    main: Some(true),
                    muted: None,
                    hidden: None,
                    locked: None,
                    subtitles: None,
                    intro: None,
                    outro: None,
                    items: vec![Item { key: "version".into(), upload: Some(id.clone()), ..Default::default() }],
                }],
            },
            None => self.base.clone(),
        };
        self.version = upload;
        self.reload(cx);
    }

    /// 切换画布节点与剪辑台两处的显示，切换后暂停，并按新的显示尺寸重新打开预览
    pub(crate) fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.compact == compact {
            return;
        }

        self.compact = compact;
        self.actual = false;
        self.last_area = Size::default();
        self.serial += 1;
        self.loading = false;

        if let Some(engine) = self.engine.take() {
            self.resume = Some((engine.preview.position(), false));
            engine.preview.pause();
        }

        cx.notify();
    }

    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 选中的片段（描边框）
    pub fn set_selected(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if self.selected != key {
            self.selected = key;
            cx.notify();
        }
    }

    fn timeline_sources(&self, store: &AppStore) -> Vec<Option<Material>> {
        let Some(board) = store.board.as_ref() else { return Vec::new() };
        self.timeline
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| item.has_source())
            .map(|item| material_of(board, item))
            .collect()
    }

    fn on_store(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if store.board.is_none() || self.timeline.tracks.is_empty() {
            return;
        }

        // 时间线可能先于素材到达，只在当前片段引用的原件变化时重建预览
        let changed = self.sources_revision != store.sources_revision && self.sources != self.timeline_sources(store);
        self.sources_revision = store.sources_revision;
        if changed || (self.engine.is_none() && !self.loading) {
            self.reload(cx);
        }
    }

    // ---------- 预览 ----------

    /// 显示尺寸对应的画布：长边取不小于显示尺寸 1.5 倍的最小档位
    fn canvas_size(&self) -> (u32, u32) {
        let (width, height) = self.fit_box();
        let long = if width > 0.0 { f64::from(width.max(height)) * 1.5 } else { 960.0 };
        let tier = f64::from(TIERS.into_iter().find(|tier| f64::from(*tier) >= long).unwrap_or(TIERS[2]));
        let even = |value: f64| ((value / 2.0).round() as u32).max(1) * 2;

        if self.ratio >= 1.0 { (even(tier), even(tier / self.ratio)) } else { (even(tier * self.ratio), even(tier)) }
    }

    /// 预览框放到最大并保持画幅
    fn fit_box(&self) -> (f32, f32) {
        let (width, height) = (f32::from(self.last_area.width), f32::from(self.last_area.height));

        if width <= 0.0 || height <= 0.0 {
            return (0.0, 0.0);
        }

        let ratio = self.ratio as f32;

        if width / height > ratio { (height * ratio, height) } else { (width, width / ratio) }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.serial += 1;

        let serial = self.serial;
        let position = self.engine.as_ref().map_or(self.state.position, |engine| engine.preview.position());
        let playing = self.engine.as_ref().is_some_and(|engine| engine.preview.is_playing());

        self.resume.get_or_insert((position, playing));

        if let Some(engine) = self.engine.take() {
            engine.preview.pause();
        }

        let store = self.store.read(cx);
        self.sources_revision = store.sources_revision;
        self.sources = self.timeline_sources(store);
        let Some(materials) = store.materials() else {
            self.loading = false;
            cx.notify();

            return;
        };

        if self.timeline.tracks.iter().all(|track| track.items.is_empty()) {
            self.loading = false;
            self.image = None;
            self.report(PreviewState::default(), cx);
            cx.notify();

            return;
        }

        self.loading = true;

        let timeline = self.timeline.clone();
        let canvas = self.canvas_size();
        let (volume, muted) = {
            let hub = &self.store.read(cx).export;

            (hub.volume, hub.muted)
        };
        let placeholder = t("agent.editing.textDefault");

        cx.notify();

        cx.spawn(async move |this, cx| {
            let built = shotpoet_core::spawn(async move {
                let files = materials.resolve(&timeline, |_, _| {}).await;

                tokio::task::spawn_blocking(move || build(&timeline, &files, canvas, volume, muted, &placeholder)).await
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.serial != serial {
                    return;
                }

                this.loading = false;

                match built {
                    Ok(Ok(Ok(built))) => this.attach(built, canvas, cx),
                    other => {
                        if let Ok(Ok(Err(message))) = other {
                            eprintln!("preview unavailable: {message}");
                        }

                        this.image = None;
                        this.report(PreviewState::default(), cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn attach(&mut self, built: Built, canvas: (u32, u32), cx: &mut Context<Self>) {
        let preview = Arc::new(built.preview);
        let (position, playing) = self.resume.take().unwrap_or((0.0, false));

        preview.seek(position);

        if playing {
            preview.play();
        }

        let id = self.serial;

        self.engine = Some(Engine { id, preview, canvas, visuals: Arc::new(built.visuals) });
        self.spawn_loop(id, cx);
        self.preparation = built.preparation.map(Arc::new);
        self.prepare(cx);
        cx.notify();
    }

    fn set_analysis(&self, analysis: Option<Analysis>, cx: &mut Context<Self>) {
        if self.store.read(cx).export.analysis != analysis {
            self.store.update(cx, |store, cx| {
                store.export.analysis = analysis;
                cx.notify();
            });
        }
    }

    /// 在后台完成抠像与防抖的分析，完成后重新打开预览；内容不变时沿用正在进行的分析，失败过的等用户重试
    fn prepare(&mut self, cx: &mut Context<Self>) {
        let Some(preparation) = self.preparation.clone() else {
            self.job = None;
            self.failed = None;
            self.set_analysis(None, cx);

            return;
        };
        let key = preparation.key;

        if self.failed == Some(key) || self.job.as_ref().is_some_and(|job| job.key == key) {
            return;
        }

        if preparation.tripped && self.failed.is_none() {
            self.job = None;
            self.failed = Some(key);
            self.set_analysis(Some(Analysis::Failed(t("effects.interrupted"))), cx);

            return;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let (send, mut receive) = futures::channel::mpsc::unbounded();

        self.failed = None;
        self.job = Some(Job { key, stop: stop.clone() });
        self.set_analysis(Some(Analysis::Running(Step::Analysing(0.0))), cx);

        std::thread::spawn(move || {
            let mut last = None;
            let result = preparation.run(&stop, |step| {
                // 只在显示的百分比变化时汇报
                let step = match step {
                    Step::Fetching(share) => Step::Fetching((share * 100.0).round() / 100.0),
                    Step::Analysing(share) => Step::Analysing((share * 100.0).round() / 100.0),
                };

                if last != Some(step) {
                    last = Some(step);

                    let _ = send.unbounded_send(Ok(step));
                }
            });

            if let Err(error) = result {
                let _ = send.unbounded_send(Err(error.to_string()));
            }
        });

        cx.spawn(async move |this, cx| {
            let mut error = None;

            while let Some(step) = receive.next().await {
                match step {
                    Ok(step) => {
                        let current = this.update(cx, |this, cx| {
                            let current = this.job.as_ref().is_some_and(|job| job.key == key);

                            if current {
                                this.set_analysis(Some(Analysis::Running(step)), cx);
                            }

                            current
                        });

                        if !matches!(current, Ok(true)) {
                            return;
                        }
                    }
                    Err(reason) => error = Some(reason),
                }
            }

            let _ = this.update(cx, |this, cx| {
                if this.job.as_ref().is_none_or(|job| job.key != key) {
                    return;
                }

                this.job = None;

                match error {
                    Some(reason) => {
                        this.failed = Some(key);
                        this.set_analysis(Some(Analysis::Failed(reason)), cx);
                    }
                    None => {
                        this.set_analysis(None, cx);
                        this.reload(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// 轮询预览：画面变化时换上新的一帧，并向存储汇报播放状态
    fn spawn_loop(&mut self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut last: Option<Arc<Vec<u8>>> = None;

            loop {
                let step = this.update(cx, |this, _| {
                    this.engine.as_ref().filter(|engine| engine.id == id).map(|engine| (engine.preview.clone(), this.selected.clone()))
                });
                let Ok(Some((preview, selected))) = step else { break };
                let playing = preview.is_playing();

                // 暂停时选中的文字完整显示，不播动画
                preview.set_still(selected.filter(|_| !playing).as_deref());

                let picture = preview.picture().filter(|picture| last.as_ref().is_none_or(|last| !Arc::ptr_eq(last, &picture.data)));
                let image = match picture {
                    Some(picture) => {
                        last = Some(picture.data.clone());
                        cx.background_executor().spawn(async move { render(&picture) }).await
                    }
                    None => None,
                };
                let state = PreviewState {
                    position: (preview.position() * 1000.0).round() / 1000.0,
                    duration: preview.duration(),
                    playing: preview.is_playing(),
                };
                let applied = this.update(cx, |this, cx| {
                    if this.engine.as_ref().is_none_or(|engine| engine.id != id) {
                        return;
                    }

                    let changed = image.is_some() || this.state != state;

                    if let Some(image) = image
                        && let Some(old) = this.image.replace(image)
                    {
                        this.stale.push(old);
                    }

                    if this.state != state {
                        this.report(state, cx);
                    }

                    if changed {
                        cx.notify();
                    }
                });

                if applied.is_err() {
                    break;
                }

                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
    }
}

impl PreviewView {
    fn report(&mut self, state: PreviewState, cx: &mut Context<Self>) {
        self.state = state;
        self.store.update(cx, |store, cx| store.report_preview(state, cx));
    }

    /// 存储里的播放指令：定位、播放、暂停与音量
    fn command(&mut self, event: &PreviewEvent, cx: &mut Context<Self>) {
        if matches!(event, PreviewEvent::Analyse) {
            self.failed = self.failed.map(|_| 0);
            self.prepare(cx);

            return;
        }

        let Some(engine) = self.engine.as_ref() else {
            // 预览打开前收到的定位与播放，打开后执行
            if let Some((position, playing)) = self.resume.as_mut() {
                match event {
                    PreviewEvent::Seek(time) => *position = *time,
                    PreviewEvent::Play => *playing = true,
                    PreviewEvent::Pause => *playing = false,
                    PreviewEvent::Toggle => *playing = !*playing,
                    PreviewEvent::Changed | PreviewEvent::Analyse => {}
                }
            }
            return;
        };
        let preview = engine.preview.clone();

        match event {
            PreviewEvent::Seek(time) => preview.seek(*time),
            PreviewEvent::Play => preview.play(),
            PreviewEvent::Pause => preview.pause(),
            PreviewEvent::Toggle => {
                if preview.is_playing() {
                    preview.pause();
                } else {
                    preview.play();
                }
            }
            PreviewEvent::Changed => {
                let hub = &self.store.read(cx).export;

                preview.set_volume(hub.volume);
                preview.set_muted(hub.muted);
            }
            PreviewEvent::Analyse => {}
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.toggle_preview(cx));
    }

    // ---------- 画面上的选择与拖动 ----------

    fn active(&self) -> Vec<Visual> {
        let time = self.state.position.min((self.state.duration - 1e-3).max(0.0));
        let mut list: Vec<Visual> = self
            .engine
            .as_ref()
            .map(|engine| {
                engine.visuals.iter().filter(|visual| time >= visual.start && time < visual.start + visual.length).cloned().collect()
            })
            .unwrap_or_default();

        list.sort_by_key(|visual| visual.track);

        list
    }

    /// 一层在预览框（`width` x `height` 像素）里的位置与尺寸；播放头在片段之外时为 `None`
    fn placed(&self, visual: &Visual, box_size: (f64, f64)) -> Placed {
        let local = (self.state.position - visual.start).max(0.0);
        let (transform, _) = transform_at(&visual.item, local);
        let (box_w, box_h) = box_size;
        let (width, height) = if visual.text {
            let canvas = self.engine.as_ref().map_or((box_w as u32, box_h as u32), |engine| engine.canvas);

            (
                visual.width * box_w / f64::from(canvas.0.max(1)) * transform.scale,
                visual.height * box_h / f64::from(canvas.1.max(1)) * transform.scale,
            )
        } else {
            let fit = if visual.item.fit.as_deref() == Some("cover") {
                (box_w / visual.width).max(box_h / visual.height)
            } else {
                (box_w / visual.width).min(box_h / visual.height)
            };

            let progress = (local / visual.length.max(1e-6)).min(1.0);
            let scale = transform.scale * (visual.zoom.0 + (visual.zoom.1 - visual.zoom.0) * progress);

            (visual.width * fit * scale, visual.height * fit * scale)
        };

        Placed { cx: box_w / 2.0 + transform.x * box_w, cy: box_h / 2.0 + transform.y * box_h, width, height, rotation: transform.rotation }
    }

    /// 指针下最上层的片段
    fn hit(&self, point: (f64, f64), box_size: (f64, f64)) -> Option<String> {
        self.active().into_iter().find_map(|visual| {
            let place = self.placed(&visual, box_size);
            let angle = -place.rotation.to_radians();
            let (dx, dy) = (point.0 - place.cx, point.1 - place.cy);
            let (lx, ly) = (dx * angle.cos() - dy * angle.sin(), dx * angle.sin() + dy * angle.cos());

            (lx.abs() <= place.width / 2.0 && ly.abs() <= place.height / 2.0).then(|| visual.item.key.clone())
        })
    }

    /// 在画面上按下：落在选中的片段上时开始移动，否则选中指针下最上层的片段（没有时取消选中）
    fn press(&mut self, position: Point<Pixels>, clicks: usize, cx: &mut Context<Self>) {
        let origin = self.frame_bounds.get().origin;
        let size = self.frame_bounds.get().size;
        let local = (f64::from(f32::from(position.x - origin.x)), f64::from(f32::from(position.y - origin.y)));
        let box_size = (f64::from(f32::from(size.width)), f64::from(f32::from(size.height)));
        let key = self.hit(local, box_size);

        if key.is_some() && key == self.selected {
            if clicks >= 2 && self.active().iter().any(|visual| visual.text && Some(&visual.item.key) == key.as_ref()) {
                cx.emit(PreviewViewEvent::EditText);

                return;
            }

            self.begin(Mode::Move, position, cx);
        } else {
            self.selected = key.clone();
            cx.emit(PreviewViewEvent::Select(key));
            cx.notify();
        }
    }

    fn begin(&mut self, mode: Mode, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else { return };
        let Some(visual) = self.active().into_iter().find(|visual| visual.item.key == key) else { return };
        let bounds = self.frame_bounds.get();
        let box_size = (f64::from(f32::from(bounds.size.width)), f64::from(f32::from(bounds.size.height)));
        let place = self.placed(&visual, box_size);
        let (base, _) = transform_at(&visual.item, (self.state.position - visual.start).max(0.0));
        let center = Point { x: f64::from(f32::from(bounds.origin.x)) + place.cx, y: f64::from(f32::from(bounds.origin.y)) + place.cy };
        let (dx, dy) = (f64::from(f32::from(position.x)) - center.x, f64::from(f32::from(position.y)) - center.y);

        self.store.update(cx, |store, cx| store.pause_preview(cx));

        self.drag = Some(Gesture {
            key,
            mode,
            tag: format!("gesture:{}", self.serial_gesture()),
            started: mode != Mode::Move,
            origin: position,
            center,
            base,
            start_distance: dx.hypot(dy).max(1.0),
            start_angle: dy.atan2(dx),
            start: visual.start,
        });
    }

    fn serial_gesture(&self) -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};

        static GESTURES: AtomicU64 = AtomicU64::new(0);

        GESTURES.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(gesture) = self.drag.as_mut() else { return };
        let bounds = self.frame_bounds.get();
        let (box_w, box_h) = (f64::from(f32::from(bounds.size.width)), f64::from(f32::from(bounds.size.height)));
        let (px_x, px_y) = (f64::from(f32::from(position.x)), f64::from(f32::from(position.y)));
        let moved = (px_x - f64::from(f32::from(gesture.origin.x))).hypot(px_y - f64::from(f32::from(gesture.origin.y)));

        if !gesture.started && moved <= 3.0 {
            return;
        }

        gesture.started = true;

        let (key, tag, start) = (gesture.key.clone(), gesture.tag.clone(), gesture.start);
        let round = |value: f64, scale: f64| (value * scale).round() / scale;
        let mut values: Vec<(&str, f64)> = Vec::new();

        match gesture.mode {
            Mode::Move => {
                let mut x = gesture.base.x + (px_x - f64::from(f32::from(gesture.origin.x))) / box_w.max(1.0);
                let mut y = gesture.base.y + (px_y - f64::from(f32::from(gesture.origin.y))) / box_h.max(1.0);
                let snap = ((x * box_w).abs() < CENTER_SNAP, (y * box_h).abs() < CENTER_SNAP);

                if snap.0 {
                    x = 0.0;
                }

                if snap.1 {
                    y = 0.0;
                }

                self.guides = snap;
                values.extend([("x", round(x, 1000.0)), ("y", round(y, 1000.0))]);
            }
            Mode::Scale => {
                let ratio = (px_x - gesture.center.x).hypot(px_y - gesture.center.y) / gesture.start_distance;

                values.push(("scale", round((gesture.base.scale * ratio).clamp(0.05, 10.0), 1000.0)));
            }
            Mode::Rotate => {
                let mut angle =
                    gesture.base.rotation + ((px_y - gesture.center.y).atan2(px_x - gesture.center.x) - gesture.start_angle).to_degrees();

                angle = ((angle + 180.0).rem_euclid(360.0)) - 180.0;

                for snap in [-180.0, -90.0, 0.0, 90.0, 180.0] {
                    if (angle - snap).abs() < ANGLE_SNAP {
                        angle = snap;
                    }
                }

                values.push(("rotation", round(angle, 10.0)));
            }
        }

        let local = (self.state.position - start).max(0.0);

        let Some(item) = self.timeline.tracks.iter_mut().flat_map(|track| &mut track.items).find(|item| item.key == key) else {
            self.finish_drag(cx);
            return;
        };

        for (prop, value) in &values {
            set_value(item, prop, local, *value);
        }

        cx.emit(PreviewViewEvent::Change { timeline: self.timeline.clone(), tag });
        self.request_reload(cx);
        cx.notify();
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.guides = (false, false);
            self.reload(cx);
        }
    }

    /// 拖动中每隔一小段时间按最新的时间线重新打开预览
    fn request_reload(&mut self, cx: &mut Context<Self>) {
        if self.reload_pending {
            return;
        }

        self.reload_pending = true;

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;

            let _ = this.update(cx, |this, cx| {
                this.reload_pending = false;

                if this.drag.is_some() {
                    this.reload(cx);
                }
            });
        })
        .detach();
    }
}

/// 改片段的画面参数：有这个参数的关键帧时改播放头处的关键帧，否则改基础值
fn set_value(item: &mut Item, prop: &str, local: f64, value: f64) {
    if let Some(frames) = item.keyframes.as_mut().and_then(|map| map.get_mut(prop)).filter(|frames| !frames.is_empty()) {
        let time = (local * 1000.0).round() / 1000.0;

        match frames.iter_mut().find(|frame| (frame.t - time).abs() < 0.02) {
            Some(frame) => frame.v = value,
            None => {
                frames.push(Keyframe { t: time, v: value, ease: None });
                frames.sort_by(|a, b| a.t.total_cmp(&b.t));
            }
        }

        return;
    }

    let transform = item.transform.get_or_insert(Transform::IDENTITY);

    match prop {
        "x" => transform.x = value,
        "y" => transform.y = value,
        "scale" => transform.scale = value,
        "rotation" => transform.rotation = value,
        _ => {}
    }
}

/// 控制条上的 36 图标按钮：圆角 10、图标 20，悬停与按下为 `alpha1` 底
fn control_button(id: &'static str, name: &'static str, label: String, pressed: bool, p: crate::theme::Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .when(pressed, |button| button.bg(p.alpha1))
        .hover(|style| style.bg(p.alpha1))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx))
        .child(icon(name, 20, if pressed { p.primary } else { p.secondary }))
}

impl PreviewView {
    /// 预览区域：画面与控制条；`fullscreen` 时铺满窗口
    /// 记录画面区域的尺寸，首次得到尺寸时打开预览
    fn measure_area(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let last = self.last_area;

        canvas(
            move |bounds, _, cx| {
                if bounds.size != last {
                    let size = bounds.size;
                    let view = view.clone();

                    cx.defer(move |cx| {
                        let _ = view.update(cx, |this, cx| {
                            let first = f32::from(this.last_area.width) <= 0.0;

                            this.last_area = size;

                            if first && this.engine.is_none() && !this.timeline.tracks.is_empty() {
                                this.reload(cx);
                            }

                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// 画布节点内的画面与控制条
    fn compact_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let PreviewState { position, duration, playing } = self.state;
        let width = f32::from(self.last_area.width);
        let share = if duration > 0.0 { (position / duration).clamp(0.0, 1.0) } else { 0.0 };
        let muted = self.store.read(cx).export.muted;
        let opening = self.loading || (self.engine.is_none() && self.image.is_none());
        let track = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let area = track.clone();
        let button = |id: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(id)
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .cursor_pointer()
                .hover(|d| d.bg(p.on_image.opacity(0.14)))
                .child(icon(glyph, 20, p.on_image))
                .tooltip(crate::ui::tooltip::text(t(label)))
        };
        let seek = div()
            .id("compact-seek")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .mx(px(4.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(p.on_image.opacity(0.25))
                    .child(div().h_full().rounded_full().bg(p.on_image).w(relative(share as f32))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let bounds = track.get();
                    let share = f32::from(event.position.x - bounds.origin.x) / f32::from(bounds.size.width).max(1.0);
                    let time = f64::from(share.clamp(0.0, 1.0)) * this.state.duration;

                    this.store.update(cx, |store, cx| store.seek_preview(time, cx));
                }),
            );

        div()
            .id("compact-preview")
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded(px(12.))
            .bg(rgb(0x000000))
            .child(self.measure_area(cx))
            .children(self.image.clone().map(|image| img(ImageSource::Render(image)).absolute().size_full().object_fit(ObjectFit::Contain)))
            .when(opening, |view| {
                view.child(
                    div().absolute().inset_0().flex().items_center().justify_center().child(crate::stages::storyboard::kit::progress_ring(
                        "compact-loading",
                        28.,
                        p.on_image,
                    )),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(6.))
                    .right(px(6.))
                    .bottom(px(6.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .px(px(4.))
                    .gap(px(4.))
                    .rounded(px(12.))
                    .bg(p.overlay_image)
                    .t_caption()
                    .text_color(p.on_image)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        button(
                            "compact-play",
                            if playing { "pause" } else { "play" },
                            if playing { "detail.video.pause" } else { "detail.video.play" },
                        )
                        .rounded_full()
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
                    )
                    .child(seek)
                    .when(width >= 304.0, |bar| {
                        bar.child(div().flex_none().child(format!("{} / {}", duration_label(position.floor()), duration_label(duration))))
                    })
                    .when(width >= 150.0, |bar| {
                        bar.child(
                            button(
                                "compact-mute",
                                if muted { "sound-off" } else { "sound" },
                                if muted { "detail.video.unmute" } else { "detail.video.mute" },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.store.update(cx, |store, cx| {
                                    store.export.muted = !store.export.muted;
                                    cx.emit(PreviewEvent::Changed);
                                });
                                cx.notify();
                            })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn content(&mut self, cx: &mut Context<Self>, fullscreen: bool) -> Div {
        let p = cx.theme();
        let (fit_w, fit_h) = self.fit_box();
        let short = short_edge(&self.resolution);
        let (box_w, box_h) = if self.actual {
            if self.ratio >= 1.0 { (short * self.ratio as f32, short) } else { (short, short / self.ratio as f32) }
        } else {
            (fit_w, fit_h)
        };
        let empty = self.state.duration <= 0.0 && !self.loading && self.engine.is_none();
        let playing = self.state.playing;
        let selection =
            self.selected.clone().filter(|_| !playing).and_then(|key| self.active().into_iter().find(|visual| visual.item.key == key));
        let placed = selection.as_ref().map(|visual| self.placed(visual, (f64::from(box_w), f64::from(box_h))));
        let bounds_cell = self.frame_bounds.clone();

        // 画面框：黑底、圆角 12，帧图片铺满
        let mut frame =
            div().id("preview-box").relative().flex_none().w(px(box_w)).h(px(box_h)).rounded(px(12.)).overflow_hidden().bg(rgb(0x000000));

        if let Some(image) = self.image.clone() {
            frame = frame
                .child(img(ImageSource::Render(image)).absolute().top_0().left_0().w(px(box_w)).h(px(box_h)).object_fit(ObjectFit::Fill));
        }

        frame = frame.child(canvas(move |bounds, _, _| bounds_cell.set(bounds), |_, _, _, _| {}).absolute().size_full()).child(
            div()
                .id("preview-hit")
                .absolute()
                .size_full()
                .when(placed.is_some(), |layer| layer.cursor(CursorStyle::OpenHand))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| this.press(event.position, event.click_count, cx)),
                ),
        );

        let store = self.store.read(cx);

        if store.client.is_com() && store.board.as_ref().is_some_and(|board| has_generated(board, &self.timeline)) {
            frame = frame.child(ai_label::mixed(p).absolute().top(px(8.)).right(px(8.)));
        }

        if self.guides.0 {
            frame = frame.child(div().absolute().top_0().bottom_0().left(px(box_w / 2.)).w(px(1.)).bg(p.accent));
        }

        if self.guides.1 {
            frame = frame.child(div().absolute().left_0().right_0().top(px(box_h / 2.)).h(px(1.)).bg(p.accent));
        }

        if empty {
            frame = frame.child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(24.))
                    .text_center()
                    .t_body()
                    .text_color(p.secondary)
                    .child(t("agent.editing.empty")),
            );
        }

        if let Some(place) = placed {
            let corners = corners_of(place);
            let accent = p.accent;
            let surface = p.surface;
            let outline = corners;

            frame = frame.child(
                canvas(
                    move |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut path = PathBuilder::stroke(px(1.5));
                        let at = |corner: (f64, f64)| point(bounds.origin.x + px(corner.0 as f32), bounds.origin.y + px(corner.1 as f32));

                        path.move_to(at(outline[0]));

                        for corner in &outline[1..] {
                            path.line_to(at(*corner));
                        }

                        path.close();

                        if let Ok(path) = path.build() {
                            window.paint_path(path, accent);
                        }
                    },
                )
                .absolute()
                .size_full(),
            );

            // 四角缩放、上方的圆点旋转；手柄在画面框坐标系里，随框的原点偏移
            let handle = |id: &'static str, at: (f64, f64), size: f32, mode: Mode, round: bool, cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .absolute()
                    .left(px(at.0 as f32 - size / 2.))
                    .top(px(at.1 as f32 - size / 2.))
                    .size(px(size))
                    .when(round, |handle| handle.rounded_full())
                    .when(!round, |handle| handle.rounded(px(2.)))
                    .bg(surface)
                    .border_color(accent)
                    .border(px(1.5))
                    .cursor(if mode == Mode::Rotate { CursorStyle::OpenHand } else { CursorStyle::ResizeUpLeftDownRight })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin(mode, event.position, cx);
                        }),
                    )
            };

            for (index, id) in ["scale-0", "scale-1", "scale-2", "scale-3"].into_iter().enumerate() {
                frame = frame.child(handle(id, corners[index], 10., Mode::Scale, false, cx));
            }

            let angle = place.rotation.to_radians();
            let top = ((corners[0].0 + corners[1].0) / 2.0 + 24.0 * angle.sin(), (corners[0].1 + corners[1].1) / 2.0 - 24.0 * angle.cos());

            frame = frame.child(handle("rotate", top, 12., Mode::Rotate, true, cx));
        }

        let area = div()
            .id("preview-area")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .when(self.actual, |area| area.overflow_scroll())
            .child(self.measure_area(cx))
            .child(frame)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.dragging() || this.drag.is_some() {
                    this.drag_to(event.position, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_drag(cx)));

        let state = self.state;
        let current = if state.position >= state.duration { state.duration } else { state.position.floor() };
        let disabled = state.duration <= 0.0;
        let play = div()
            .id("preview-play")
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(p.accent)
            .when(disabled, |button| button.opacity(0.48))
            .when(!disabled, |button| {
                button
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.9))
                    .active(|style| style.opacity(0.8))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
            })
            .tooltip({
                let label = t(if playing { "detail.video.pause" } else { "detail.video.play" });

                move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
            })
            .child(icon(if playing { "pause-square" } else { "play-square" }, 20, p.on_image));
        let fit = control_button(
            "preview-fit",
            "zoom-focus",
            t(if self.actual { "agent.workspace.fit" } else { "agent.workspace.actualSize" }),
            self.actual,
            p,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.actual = !this.actual;
            cx.notify();
        }));
        let full = control_button(
            "preview-full",
            if fullscreen { "fullscreen-exit" } else { "fullscreen" },
            t(if fullscreen { "agent.workspace.exitFullscreen" } else { "agent.workspace.fullscreen" }),
            false,
            p,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.fullscreen = !this.fullscreen;
            window.toggle_fullscreen();
            cx.notify();
        }));
        let bar = div()
            .mt(px(16.))
            .h(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .t_small()
                    .whitespace_nowrap()
                    .child(div().text_color(p.accent).child(duration_label(current)))
                    .child(div().ml(px(8.)).text_color(p.secondary).child(format!("/  {}", duration_label(state.duration)))),
            )
            .child(play)
            .child(div().flex().items_center().gap(px(8.)).child(fit).child(full));

        div().v_flex().size_full().min_h_0().child(area).child(bar)
    }
}

/// 选择框的四个角（左上、右上、右下、左下），按旋转后的位置
fn corners_of(place: Placed) -> [(f64, f64); 4] {
    let (sin, cos) = place.rotation.to_radians().sin_cos();
    let (hw, hh) = (place.width / 2.0, place.height / 2.0);
    let at = |x: f64, y: f64| (place.cx + x * cos - y * sin, place.cy + x * sin + y * cos);

    [at(-hw, -hh), at(hw, -hh), at(hw, hh), at(-hw, hh)]
}

impl Render for PreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.stale.drain(..) {
            let _ = window.drop_image(old);
        }

        let p = cx.theme();

        if self.compact {
            return self.compact_view(cx);
        }

        if self.fullscreen {
            let size = window.viewport_size();
            let content = self.content(cx, true);

            return div()
                .size_full()
                .child(
                    deferred(
                        anchored()
                            .position(point(px(0.), px(0.)))
                            .snap_to_window()
                            .child(div().w(size.width).h(size.height).bg(p.surface).p(px(24.)).child(content)),
                    )
                    .with_priority(10),
                )
                .into_any_element();
        }

        self.content(cx, false).into_any_element()
    }
}
