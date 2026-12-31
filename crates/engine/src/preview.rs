//! 预览与播放：画面在自己的线程里合成，时钟跟随声音输出。声音输出由整个进程共用，同一时间只有一个预览在播放

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::Duration;

use concat_doc::model::Frame as Settings;
use concat_doc::time::Rate;
use concat_export::{ColorSpace, ExportClip};
use concat_host::playback::{ClipSpec, Playback, PlaybackEvents, audible};
use concat_host::preview::{FrameSpec, Monitor};

use crate::engine;
use crate::error::{Error, Result};
use crate::scene::Scene;

/// 播放时提前解码的帧数
const AHEAD: u32 = 8;

static SILENT: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// 本进程的所有预览只输出静音，播放时钟照常推进
pub fn silence() {
    SILENT.store(true, Ordering::Relaxed);
}

/// 一帧画面：RGBA
#[derive(Clone)]
pub struct Picture {
    pub data: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// 时间线时间（秒）
    pub time: f64,
}

struct Events;

impl PlaybackEvents for Events {
    fn position(&self, _: f64) {}

    fn error(&self, message: String) {
        eprintln!("playback: {message}");
    }
}

/// 声音输出与正在使用它的预览
struct Output {
    playback: Arc<Playback>,
    owner: Mutex<u64>,
}

static OUTPUT: LazyLock<std::result::Result<Output, String>> =
    LazyLock::new(|| Ok(Output { playback: Playback::start(Arc::new(Events))?, owner: Mutex::new(0) }));

fn output() -> Result<&'static Output> {
    OUTPUT.as_ref().map_err(|reason| Error::Engine(reason.clone()))
}

struct State {
    /// 停住的位置，播放时以声音输出的时钟为准
    position: f64,
    playing: bool,
    volume: f32,
    muted: bool,
    still: Option<String>,
    clips: Arc<Vec<ExportClip>>,
    /// 有要重新合成的画面
    dirty: bool,
    closed: bool,
    picture: Option<Picture>,
}

struct Shared {
    id: u64,
    scene: Scene,
    specs: Vec<ClipSpec>,
    root: PathBuf,
    output: &'static Output,
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    /// 把声音交给输出，音量乘进每个片段
    fn load(&self, volume: f32, muted: bool) {
        let mut specs = self.specs.clone();

        for spec in &mut specs {
            spec.volume *= volume;

            for key in &mut spec.volume_curve {
                key.gain *= f64::from(volume);
            }
        }

        self.output.playback.set_muted(muted || SILENT.load(Ordering::Relaxed));
        self.output.playback.set_clips(self.root.clone(), specs);
    }

    /// 此刻的位置；播完或输出被别的预览占用时停下
    fn position(&self, state: &mut State) -> f64 {
        if !state.playing {
            return state.position;
        }

        let owner = self.output.owner.lock().unwrap();

        if *owner != self.id {
            state.playing = false;
            return state.position;
        }

        state.position = self.output.playback.position_now().min(self.scene.duration);

        if state.position >= self.scene.duration {
            self.output.playback.pause();
            state.playing = false;
            state.dirty = true;
        }

        state.position
    }

    fn run(&self) {
        let monitor = Monitor::new();
        let mut settings = Settings::hd();
        let mut last = -1;

        if let Ok(rate) = Rate::new(self.scene.fps, 1) {
            settings.rate = rate;
        }

        loop {
            let (clips, time, moving) = {
                let mut state = self.state.lock().unwrap();

                while !state.closed && !state.dirty && !state.playing {
                    state = self.wake.wait(state).unwrap();
                }

                if state.closed {
                    return;
                }

                let time = self.position(&mut state);
                let index = (time * f64::from(self.scene.fps)) as i64;

                if !state.dirty && index == last {
                    drop(self.wake.wait_timeout(state, Duration::from_millis(3)).unwrap());
                    continue;
                }

                state.dirty = false;
                last = index;

                (state.clips.clone(), time, state.playing)
            };
            // 末尾取最后一帧
            let limit = (self.scene.duration - 0.5 / f64::from(self.scene.fps)).max(0.0);
            let spec = FrameSpec {
                time: time.min(limit),
                width: self.scene.width,
                height: self.scene.height,
                moving,
                color_space: ColorSpace::Sdr,
                canvas: [0, 0, 0, 255],
                nearest: !moving,
            };

            if moving {
                monitor.prefetch(clips.clone(), &settings, spec, AHEAD);
            }

            let exact = self.show(monitor.frame_pixels(clips.clone(), &settings, spec), time);

            // 先给出手边最近的一帧，再换成准确的
            if !exact && !self.state.lock().unwrap().dirty {
                self.show(monitor.frame_pixels(clips, &settings, FrameSpec { nearest: false, ..spec }), time);
            }
        }
    }

    /// 换上合成好的一帧，返回它是不是准确的
    fn show(&self, drawn: std::result::Result<(Vec<u8>, bool), String>, time: f64) -> bool {
        match drawn {
            Ok((data, exact)) => {
                let picture = Picture { data: Arc::new(data), width: self.scene.width, height: self.scene.height, time };

                self.state.lock().unwrap().picture = Some(picture);

                exact
            }
            Err(reason) => {
                eprintln!("preview: {reason}");

                true
            }
        }
    }
}

/// 一条时间线的预览
pub struct Preview(Arc<Shared>);

impl Preview {
    pub fn open(scene: Scene, volume: f32, muted: bool) -> Result<Preview> {
        let clips = Arc::new(scene.list(None));
        let shared = Arc::new(Shared {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            specs: audible(&clips),
            root: engine()?.root.clone(),
            output: output()?,
            state: Mutex::new(State {
                position: 0.0,
                playing: false,
                volume,
                muted,
                still: None,
                clips,
                dirty: true,
                closed: false,
                picture: None,
            }),
            wake: Condvar::new(),
            scene,
        });

        // 没有别的预览在播放时先解码声音
        {
            let mut owner = shared.output.owner.lock().unwrap();

            if !shared.output.playback.is_playing() {
                *owner = shared.id;
                shared.load(volume, muted);
            }
        }

        let worker = shared.clone();

        std::thread::Builder::new().name("preview".into()).spawn(move || worker.run())?;

        Ok(Preview(shared))
    }

    fn change(&self, change: impl FnOnce(&Shared, &mut State)) {
        change(&self.0, &mut self.0.state.lock().unwrap());
        self.0.wake.notify_all();
    }

    /// 停在末尾时从头播放
    pub fn play(&self) {
        self.change(|shared, state| {
            if state.playing {
                return;
            }

            if state.position >= shared.scene.duration {
                state.position = 0.0;
            }

            let mut owner = shared.output.owner.lock().unwrap();

            if *owner != shared.id {
                *owner = shared.id;
                shared.load(state.volume, state.muted);
            }

            shared.output.playback.play(state.position);
            state.playing = true;
        });
    }

    pub fn pause(&self) {
        self.change(|shared, state| {
            shared.position(state);

            if std::mem::take(&mut state.playing) {
                shared.output.playback.pause();
            }

            state.dirty = true;
        });
    }

    /// 定位到 `time`（时间线秒），播放时继续播放
    pub fn seek(&self, time: f64) {
        self.change(|shared, state| {
            shared.position(state);
            state.position = if time.is_finite() { time.clamp(0.0, shared.scene.duration) } else { 0.0 };
            state.dirty = true;

            if state.playing {
                shared.output.playback.seek(state.position);
            }
        });
    }

    pub fn position(&self) -> f64 {
        self.0.position(&mut self.0.state.lock().unwrap())
    }

    pub fn is_playing(&self) -> bool {
        let mut state = self.0.state.lock().unwrap();

        self.0.position(&mut state);

        state.playing
    }

    pub fn duration(&self) -> f64 {
        self.0.scene.duration
    }

    pub fn size(&self) -> (u32, u32) {
        (self.0.scene.width, self.0.scene.height)
    }

    pub fn text_sizes(&self) -> &std::collections::HashMap<String, (u32, u32)> {
        &self.0.scene.text_sizes
    }

    pub fn set_volume(&self, volume: f32) {
        self.change(|shared, state| {
            state.volume = volume;

            if *shared.output.owner.lock().unwrap() == shared.id {
                shared.load(volume, state.muted);
            }
        });
    }

    pub fn set_muted(&self, muted: bool) {
        self.change(|shared, state| {
            state.muted = muted;

            if *shared.output.owner.lock().unwrap() == shared.id {
                shared.output.playback.set_muted(muted || SILENT.load(Ordering::Relaxed));
            }
        });
    }

    /// 不播放动画、完整显示的文字片段
    pub fn set_still(&self, still: Option<&str>) {
        self.change(|shared, state| {
            if state.still.as_deref() != still {
                state.still = still.map(str::to_owned);
                state.clips = Arc::new(shared.scene.list(still));
                state.dirty = true;
            }
        });
    }

    /// 最近合成的一帧
    pub fn picture(&self) -> Option<Picture> {
        self.0.state.lock().unwrap().picture.clone()
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.change(|shared, state| {
            state.closed = true;

            let mut owner = shared.output.owner.lock().unwrap();

            if *owner == shared.id {
                *owner = 0;
                shared.output.playback.pause();
                shared.output.playback.set_clips(shared.root.clone(), Vec::new());
            }
        });
    }
}
