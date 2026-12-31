//! 画布的播放器与音频波形。播放器在线程退出后交还播放名额

use super::*;
use crate::stages::storyboard::player::render_image;
use shotpoet_player::{AudioReader, Player, PlayerOptions, PlayerState, Sequence, Source};
use std::sync::{Arc, Weak};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub(super) const BARS: usize = 52;

#[derive(Clone, Copy)]
pub(super) struct Wave {
    pub levels: [f32; BARS],
    pub duration: f64,
}

impl Wave {
    /// 读取整段声音的波形，没有声音或读不到时为空。丢弃这个任务会停止解码
    pub async fn load(input: Input, asset: String) -> Option<Self> {
        let source = input.resolve(asset).await;
        let alive = Arc::new(());
        let watch = Arc::downgrade(&alive);
        let wave = shotpoet_player::spawn(move || Self::read(&source, watch)).await.ok();
        drop(alive);
        wave
    }

    fn read(source: &Source, alive: Weak<()>) -> shotpoet_player::Result<Self> {
        const RATE: usize = 8000;
        let mut reader = AudioReader::open(source, RATE as u32, 1, 1.)?;
        let mut peaks = Vec::new();
        let mut samples = Vec::with_capacity(RATE);
        let mut count = 0;
        loop {
            if alive.strong_count() == 0 {
                return Err(shotpoet_player::Error::Closed);
            }
            samples.clear();
            let n = reader.read(RATE, &mut samples)?;
            count += n;
            peaks.extend(samples.chunks(RATE / 100).map(|part| part.iter().fold(0_f32, |peak, x| peak.max(x.abs()))));
            if n < RATE {
                break;
            }
        }
        if peaks.is_empty() {
            return Err(shotpoet_player::Error::NoAudio);
        }
        let mut levels = std::array::from_fn(|i| {
            let start = peaks.len() * i / BARS;
            let end = (peaks.len() * (i + 1) / BARS).max(start + 1);
            peaks[start..end].iter().sum::<f32>() / (end - start) as f32
        });
        let peak = levels.iter().copied().fold(f32::EPSILON, f32::max);
        levels.iter_mut().for_each(|x| *x /= peak);
        Ok(Self { levels, duration: count as f64 / RATE as f64 })
    }
}

#[derive(Clone)]
pub(in crate::canvas) struct Input {
    pub remote: Source,
    pub local: Option<Arc<shotpoet_local::Workspace>>,
    pub gate: Arc<Semaphore>,
}

impl Input {
    pub(in crate::canvas) async fn resolve(self, id: String) -> Source {
        if let Some(local) = self.local
            && let Ok(Some(path)) = shotpoet_core::spawn(async move { local.locate(&id, None).await.ok().flatten() }).await
        {
            return Source::path(path);
        }
        self.remote
    }
}

struct Stream(Option<(Player, OwnedSemaphorePermit)>);

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some((player, permit)) = self.0.take() {
            player.set_muted(true);
            player.pause();
            // 播放器析构会等待解码线程退出
            drop(shotpoet_player::spawn(move || {
                drop(player);
                drop(permit);
                Ok(())
            }));
        }
    }
}

pub(super) struct Face {
    pub ui: Card,
    pub manual: bool,
    input: Input,
    frame: Option<Arc<RenderImage>>,
    seeking: Option<Bounds<Pixels>>,
    playback: Option<Task<()>>,
    stream: Option<Stream>,
    sound: bool,
    wave: Option<Task<()>>,
}

impl Face {
    pub fn new(ui: Card, input: Input, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.stop(cx)).detach();
        let mut this =
            Self { ui, input, manual: false, frame: None, seeking: None, playback: None, stream: None, sound: false, wave: None };
        // 画布上的波形由画布统一读取
        if this.ui.track.audio && matches!(this.ui.controller, Controller::Preview(_)) {
            let input = this.input.clone();
            let id = this.ui.track.asset.clone();
            this.wave = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let Some(wave) = Wave::load(input, id).await else { return };
                let _ = this.update(cx, |this, cx| this.set_wave(wave, cx));
            }));
        }
        this
    }

    pub fn set_wave(&mut self, wave: Wave, cx: &mut Context<Self>) {
        if self.stream.is_none() {
            self.ui.duration = wave.duration;
        }
        self.ui.wave = Some(wave);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut App) {
        self.seeking = None;
        self.wave = None;
        self.playback = None;
        self.stream = None;
        if let Some(old) = self.frame.take() {
            cx.drop_image(old, None);
        }
    }

    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        self.ui.playing = false;
        self.playback = None;
        self.stream = None;
        self.seeking = None;
        cx.notify();
    }

    pub fn decoding(&self) -> bool {
        self.playback.is_some() && (self.ui.playing || self.stream.is_none())
    }

    pub fn position(&self) -> f64 {
        self.player().map_or(self.ui.progress * self.ui.duration, Player::position)
    }

    fn player(&self) -> Option<&Player> {
        self.stream.as_ref()?.0.as_ref().map(|(player, _)| player)
    }

    pub fn start_seek(&mut self, x: Pixels, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.seeking = Some(bounds);
        self.command(Action::Seek(fraction(x, bounds)), cx);
    }

    fn end_seek(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(bounds) = self.seeking.take() {
            self.command(Action::Seek(fraction(e.position.x, bounds)), cx);
        }
    }

    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.ui.muted == muted {
            return;
        }
        self.ui.muted = muted;
        // 静音打开的播放器没有音轨，播放中或悬停预览加载中开启声音时从原位置重开
        let preview = !self.manual && self.playback.is_some() && self.stream.is_none();
        if !muted && !self.sound && (self.ui.playing || preview) {
            if let Some(player) = self.player() {
                self.ui.progress = (player.position() / player.duration()).clamp(0., 1.);
            }
            self.playback = None;
            self.stream = None;
            self.open(cx);
        } else if let Some(player) = self.player() {
            player.set_muted(muted);
        }
        cx.notify();
    }

    pub fn command(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Preview => {}
            Action::Toggle => self.ui.playing = !self.ui.playing,
            Action::Mute => return self.set_muted(!self.ui.muted, cx),
            Action::Seek(fraction) => self.ui.progress = fraction,
        }
        self.manual = !matches!(action, Action::Preview);
        let ui = &self.ui;
        let (playing, muted, time) = (ui.playing, ui.muted, ui.progress * ui.duration);
        if !muted && !self.sound && playing {
            self.playback = None;
            self.stream = None;
        }
        if let Some(player) = self.player() {
            player.set_muted(muted);
            if matches!(action, Action::Seek(_)) {
                player.seek(time);
            }
            if playing {
                player.play();
            } else {
                player.pause();
            }
        } else if self.playback.is_none() && (!self.manual || playing || !self.ui.track.audio && matches!(action, Action::Seek(_))) {
            self.open(cx);
        }
        cx.notify();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let input = self.input.clone();
        let gate = input.gate.clone();
        let id = self.ui.track.asset.clone();
        let preview = !self.manual;
        let max_edge = if matches!(self.ui.controller, Controller::Preview(_)) { 1920 } else { 960 };
        let sound = !self.ui.muted;
        self.sound = sound;
        self.ui.failed = false;
        self.playback = Some(cx.spawn(async move |this, cx| {
            if preview {
                cx.background_executor().timer(Duration::from_millis(175)).await;
            }
            let Ok(permit) = gate.acquire_owned().await else { return };
            let source = input.resolve(id).await;
            let result = shotpoet_player::spawn(move || {
                let options = PlayerOptions { max_edge, fps: Some(30.), audio: sound, ..Default::default() };
                let player = Player::open_sequence(Sequence::single(source)?, options)?;
                Ok(Stream(Some((player, permit))))
            })
            .await;
            let Ok(stream) = result else {
                let _ = this.update(cx, |this, cx| this.fail(cx));
                return;
            };
            let Ok((mut frames, mut states, audio)) = this.update(cx, |this, _| {
                this.ui.playing |= !this.manual;
                this.stream = Some(stream);
                let player = this.player().unwrap();
                let duration = player.duration();
                player.set_muted(this.ui.muted);
                if this.ui.progress > 0. {
                    player.seek(this.ui.progress * duration);
                }
                if this.ui.playing {
                    player.play();
                }
                let result = (player.frames(), player.state_changes(), this.ui.track.audio);
                this.ui.duration = duration;
                result
            }) else {
                return;
            };
            let mut dirty = true;
            loop {
                let _ = states.borrow_and_update();
                let frame =
                    if !audio && (dirty || frames.has_changed().unwrap_or(false)) { frames.borrow_and_update().clone() } else { None };
                dirty = false;
                let image = if let Some(frame) = frame {
                    Some(cx.background_executor().spawn(async move { render_image(&frame) }).await)
                } else {
                    None
                };
                let Ok(Some(playing)) = this.update(cx, |this, cx| this.advance(image, cx)) else { return };
                tokio::select! {
                    _ = states.changed() => {},
                    _ = frames.changed(), if !audio && !playing => dirty = true,
                    _ = cx.background_executor().timer(Duration::from_millis(33)), if playing => {},
                }
            }
        }));
    }

    fn fail(&mut self, cx: &mut Context<Self>) {
        self.ui.playing = false;
        self.ui.failed = true;
        self.playback = None;
        self.stream = None;
        cx.notify();
    }

    fn advance(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) -> Option<bool> {
        if let Some(image) = image
            && let Some(old) = self.frame.replace(image)
        {
            cx.drop_image(old, None);
        }
        let player = self.player()?;
        match player.state() {
            PlayerState::Ended if self.ui.track.audio => {
                player.seek(0.);
                self.manual = false;
                self.ui.playing = false;
                self.ui.progress = 0.;
            }
            PlayerState::Ended => player.play(),
            PlayerState::Error(_) => {
                self.fail(cx);
                return None;
            }
            _ => self.ui.progress = (player.position() / player.duration()).clamp(0., 1.),
        }
        cx.notify();
        Some(self.ui.playing)
    }
}

impl Render for Face {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ui.view(self.frame.clone(), cx.theme()).when(matches!(self.ui.controller, Controller::Preview(_)), |view| {
            view.on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some(bounds) = this.seeking {
                    this.command(Action::Seek(fraction(e.position.x, bounds)), cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_seek))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_seek))
        })
    }
}
