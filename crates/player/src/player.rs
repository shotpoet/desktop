//! 播放器：播放单个素材，后台线程解码画面，音频经 `cpal` 输出；有音频时以音频时钟为准（画面追赶声音），
//! 没有音频设备或没有声音时降级为墙钟。画面通过 `tokio::sync::watch` 或回调推送最新一帧（落后就丢帧，不积压）

use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use tokio::sync::watch;

use crate::{
    audio::AudioReader,
    error::{Error, Result},
    frame::{Frame, Size},
    media::{MediaInfo, probe},
    source::Source,
    video::Decoder,
};

/// 音频环形缓冲里保持的缓冲时长（秒）
const AUDIO_BUFFER: f64 = 0.3;
/// 每次解码的帧数
const AUDIO_CHUNK: usize = 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerState {
    Paused,
    Playing,
    /// 播到了末尾；再次 `play` 从头开始
    Ended,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct PlayerOptions {
    /// 画面长边上限，默认 1920，不放大
    pub max_edge: u32,
    /// 画面帧率，默认取素材的帧率（限制在 10 到 60 之间），没有时为 30
    pub fps: Option<f64>,
    /// 是否输出声音；关闭时只用墙钟同步
    pub audio: bool,
    pub volume: f32,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        PlayerOptions { max_edge: 1920, fps: None, audio: true, volume: 1.0 }
    }
}

/// 播放统计；丢帧数只在 1 倍速、素材为恒定帧率时有意义
#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerStats {
    /// 已推送的画面数
    pub frames_shown: u64,
    /// 累计播放的素材时间（秒）
    pub played_seconds: f64,
    /// 按素材帧率应当显示的帧数
    pub frames_expected: f64,
    /// 应显示而没有显示的帧数
    pub frames_dropped: f64,
    /// 每次取画面的平均耗时（毫秒）
    pub render_ms_avg: f64,
    pub audio_clock: bool,
}

#[derive(Default)]
struct Stats {
    shown: u64,
    played: f64,
    render_total: f64,
    render_count: u64,
}

struct Ctl {
    playing: bool,
    /// 锚点位置（秒）：播放时间 = 锚点 + 锚点之后经过的时间 x 倍速
    pos: f64,
    rate: f64,
    wall: Instant,
    /// 每次重新锚定（播放、定位、变速）加一，音频线程据此丢弃缓冲重新开始
    epoch: u64,
    refresh: bool,
    closed: bool,
    ended: bool,
    audio_clock: bool,
}

struct Ring {
    buf: VecDeque<f32>,
    epoch: u64,
    /// 设备已取走的帧数（只计真实样本，欠载时的静音不计）
    consumed: u64,
    anchor: u64,
    /// 设备缓冲里排队的时长（秒）
    latency: f64,
    running: bool,
    rate: u32,
    channels: u16,
}

type StateCallback = Arc<dyn Fn(&PlayerState) + Send + Sync>;
type FrameCallback = Arc<dyn Fn(&Frame) + Send + Sync>;

struct Shared {
    ctl: Mutex<Ctl>,
    cv: Condvar,
    ring: Mutex<Ring>,
    volume: AtomicU32,
    muted: AtomicBool,
    frame_tx: watch::Sender<Option<Frame>>,
    state_tx: watch::Sender<PlayerState>,
    state_callbacks: Mutex<Vec<StateCallback>>,
    frame_callbacks: Mutex<Vec<FrameCallback>>,
    stats: Mutex<Stats>,
    source: Source,
    info: MediaInfo,
    duration: f64,
    canvas: (u32, u32),
}

impl Shared {
    /// 当前播放位置
    fn position_locked(&self, ctl: &Ctl) -> f64 {
        if !ctl.playing {
            return ctl.pos;
        }

        let elapsed = if ctl.audio_clock {
            let ring = self.ring.lock().unwrap();

            ((ring.consumed - ring.anchor) as f64 / f64::from(ring.rate.max(1)) - ring.latency).max(0.0)
        } else {
            ctl.wall.elapsed().as_secs_f64()
        };

        (ctl.pos + elapsed * ctl.rate).min(self.duration)
    }

    /// 以当前位置（或 `to`）为新的锚点，丢弃音频缓冲；位置之前播放的时间计入统计
    fn rebase(&self, ctl: &mut Ctl, to: Option<f64>, playing: bool) {
        let current = self.position_locked(ctl);

        if ctl.playing {
            self.stats.lock().unwrap().played += (current - ctl.pos).max(0.0);
        }

        ctl.pos = to.unwrap_or(current).clamp(0.0, self.duration);
        ctl.playing = playing;
        ctl.epoch += 1;
        ctl.wall = Instant::now();

        let mut ring = self.ring.lock().unwrap();

        ring.buf.clear();
        ring.epoch = ctl.epoch;
        ring.anchor = ring.consumed;
        ring.running = ctl.playing && ctl.audio_clock;
    }

    fn set_state(&self, state: PlayerState) {
        if *self.state_tx.borrow() == state {
            return;
        }

        self.state_tx.send_replace(state.clone());

        let callbacks = self.state_callbacks.lock().unwrap().clone();

        for callback in callbacks {
            callback(&state);
        }
    }

    fn publish(&self, frame: Frame) {
        self.stats.lock().unwrap().shown += 1;
        self.frame_tx.send_replace(Some(frame.clone()));

        let callbacks = self.frame_callbacks.lock().unwrap().clone();

        for callback in callbacks {
            callback(&frame);
        }
    }

    /// 停止播放并报告错误
    fn fail(&self, message: String) {
        {
            let mut ctl = self.ctl.lock().unwrap();

            self.rebase(&mut ctl, None, false);
        }

        self.set_state(PlayerState::Error(message));
    }
}

pub struct Player {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Player {
    /// 打开素材（本机路径、URL 或 `Source`），默认选项；会探测素材并打开音频设备，阻塞调用线程
    pub fn open(source: impl Into<Source>) -> Result<Player> {
        Player::open_with(source, PlayerOptions::default())
    }

    pub fn open_with(source: impl Into<Source>, options: PlayerOptions) -> Result<Player> {
        let source = source.into();
        let info = probe(&source)?;

        if info.is_image || info.duration <= 0.0 {
            return Err(Error::Invalid("没有可播放的内容".into()));
        }

        let canvas = canvas_of(&info, options.max_edge);
        let fps = options.fps.unwrap_or_else(|| if info.fps > 0.0 { info.fps.clamp(10.0, 60.0) } else { 30.0 }).clamp(1.0, 240.0);
        let (frame_tx, _) = watch::channel(None);
        let (state_tx, _) = watch::channel(PlayerState::Paused);
        let shared = Arc::new(Shared {
            ctl: Mutex::new(Ctl {
                playing: false,
                pos: 0.0,
                rate: 1.0,
                wall: Instant::now(),
                epoch: 0,
                refresh: true,
                closed: false,
                ended: false,
                audio_clock: false,
            }),
            cv: Condvar::new(),
            ring: Mutex::new(Ring {
                buf: VecDeque::new(),
                epoch: 0,
                consumed: 0,
                anchor: 0,
                latency: 0.0,
                running: false,
                rate: 48000,
                channels: 2,
            }),
            volume: AtomicU32::new(options.volume.clamp(0.0, 1.0).to_bits()),
            muted: AtomicBool::new(false),
            frame_tx,
            state_tx,
            state_callbacks: Mutex::new(Vec::new()),
            frame_callbacks: Mutex::new(Vec::new()),
            stats: Mutex::new(Stats::default()),
            duration: info.duration,
            canvas,
            source,
            info,
        });
        let mut threads = Vec::new();

        if options.audio && shared.info.has_audio {
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let audio_shared = shared.clone();

            threads.push(
                thread::Builder::new()
                    .name("shotpoet-audio".into())
                    .spawn(move || audio_main(audio_shared, ready_tx))
                    .map_err(|error| Error::Invalid(error.to_string()))?,
            );

            // 没有音频设备或打开失败时静默降级为墙钟
            if matches!(ready_rx.recv(), Ok(Ok(()))) {
                shared.ctl.lock().unwrap().audio_clock = true;
            }
        }

        let decoder = if shared.info.has_video { Some(Decoder::open(shared.source.clone())?) } else { None };
        let render_shared = shared.clone();

        threads.push(
            thread::Builder::new()
                .name("shotpoet-render".into())
                .spawn(move || render_main(render_shared, decoder, fps))
                .map_err(|error| Error::Invalid(error.to_string()))?,
        );

        Ok(Player { shared, threads: Mutex::new(threads) })
    }

    pub fn play(&self) {
        let shared = &self.shared;

        {
            let mut ctl = shared.ctl.lock().unwrap();

            if ctl.playing || ctl.closed {
                return;
            }

            // 播完后再播放，或停在末尾时，从头开始
            if ctl.ended || ctl.pos >= shared.duration {
                ctl.pos = 0.0;
                ctl.ended = false;
                ctl.refresh = true;
            }

            let start = ctl.pos;

            shared.rebase(&mut ctl, Some(start), true);
        }

        shared.cv.notify_all();
        shared.set_state(PlayerState::Playing);
    }

    pub fn pause(&self) {
        let shared = &self.shared;

        {
            let mut ctl = shared.ctl.lock().unwrap();

            if !ctl.playing {
                return;
            }

            shared.rebase(&mut ctl, None, false);
        }

        shared.cv.notify_all();
        shared.set_state(PlayerState::Paused);
    }

    /// 定位到 `time`（时间线秒）；暂停时也会刷新一帧画面
    pub fn seek(&self, time: f64) {
        let shared = &self.shared;
        let playing = {
            let mut ctl = shared.ctl.lock().unwrap();
            let target = if time.is_finite() { time } else { 0.0 };

            let playing = ctl.playing;

            ctl.ended = false;
            ctl.refresh = true;
            shared.rebase(&mut ctl, Some(target), playing);

            playing
        };

        shared.cv.notify_all();

        // 从「播完」状态定位后回到暂停
        if !playing && matches!(*shared.state_tx.borrow(), PlayerState::Ended) {
            shared.set_state(PlayerState::Paused);
        }
    }

    /// 倍速，限制在 0.25 到 4 之间
    pub fn set_rate(&self, rate: f64) {
        let shared = &self.shared;

        {
            let mut ctl = shared.ctl.lock().unwrap();
            let current = shared.position_locked(&ctl);

            if ctl.playing {
                shared.stats.lock().unwrap().played += (current - ctl.pos).max(0.0);
            }

            ctl.pos = current;
            ctl.rate = if rate.is_finite() { rate.clamp(0.25, 4.0) } else { 1.0 };
            ctl.epoch += 1;
            ctl.wall = Instant::now();

            let mut ring = shared.ring.lock().unwrap();

            ring.buf.clear();
            ring.epoch = ctl.epoch;
            ring.anchor = ring.consumed;
        }

        shared.cv.notify_all();
    }

    pub fn rate(&self) -> f64 {
        self.shared.ctl.lock().unwrap().rate
    }

    /// 当前播放位置（时间线秒）
    pub fn position(&self) -> f64 {
        let ctl = self.shared.ctl.lock().unwrap();

        self.shared.position_locked(&ctl)
    }

    pub fn duration(&self) -> f64 {
        self.shared.duration
    }

    pub fn state(&self) -> PlayerState {
        self.shared.state_tx.borrow().clone()
    }

    pub fn is_playing(&self) -> bool {
        self.shared.ctl.lock().unwrap().playing
    }

    /// 音量 0 到 1
    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    /// 画布尺寸（推送的画面都是这个尺寸）
    pub fn canvas_size(&self) -> (u32, u32) {
        self.shared.canvas
    }

    /// 是否以音频时钟同步（否则为墙钟）
    pub fn uses_audio_clock(&self) -> bool {
        self.shared.ctl.lock().unwrap().audio_clock
    }

    /// 最新一帧的接收端：只保留最新值，消费慢时中间的帧被丢弃
    pub fn frames(&self) -> watch::Receiver<Option<Frame>> {
        self.shared.frame_tx.subscribe()
    }

    /// 最新一帧
    pub fn frame(&self) -> Option<Frame> {
        self.shared.frame_tx.borrow().clone()
    }

    /// 状态变化的接收端
    pub fn state_changes(&self) -> watch::Receiver<PlayerState> {
        self.shared.state_tx.subscribe()
    }

    /// 状态变化回调（播放中、暂停、结束、出错）：在引起变化的线程里同步调用，不要在里面做耗时的事或再调用同一播放器的 `play` 等方法
    pub fn on_state(&self, callback: impl Fn(&PlayerState) + Send + Sync + 'static) {
        self.shared.state_callbacks.lock().unwrap().push(Arc::new(callback));
    }

    /// 新画面回调：在渲染线程里同步调用，回调慢会拖慢播放，需要异步处理时用 `frames()`
    pub fn on_frame(&self, callback: impl Fn(&Frame) + Send + Sync + 'static) {
        self.shared.frame_callbacks.lock().unwrap().push(Arc::new(callback));
    }

    pub fn stats(&self) -> PlayerStats {
        let shared = &self.shared;
        let ctl = shared.ctl.lock().unwrap();
        let stats = shared.stats.lock().unwrap();
        let mut played = stats.played;

        if ctl.playing {
            played += (shared.position_locked(&ctl) - ctl.pos).max(0.0);
        }

        let fps = if shared.info.has_video { shared.info.fps } else { 0.0 };
        let expected = played * fps;

        PlayerStats {
            frames_shown: stats.shown,
            played_seconds: played,
            frames_expected: expected,
            frames_dropped: (expected - stats.shown as f64).max(0.0),
            render_ms_avg: if stats.render_count > 0 { stats.render_total / stats.render_count as f64 } else { 0.0 },
            audio_clock: ctl.audio_clock,
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        {
            let mut ctl = self.shared.ctl.lock().unwrap();

            ctl.closed = true;
            ctl.playing = false;
        }

        self.shared.cv.notify_all();

        for handle in self.threads.lock().unwrap().drain(..) {
            let _ = handle.join();
        }
    }
}

#[cfg(target_os = "macos")]
fn frame_timer() -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::{FromRawFd as _, OwnedFd};

    // 成功时返回独立的队列描述符，归渲染线程持有
    let fd = unsafe { libc::kqueue() };

    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// 播放期间使用精确定时器，暂停时仍由条件变量唤醒
#[cfg(target_os = "macos")]
fn wait_for_frame(timer: &std::os::fd::OwnedFd, delay: Duration) {
    use std::os::fd::AsRawFd as _;

    let event = libc::kevent {
        ident: 1,
        filter: libc::EVFILT_TIMER,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_NSECONDS | libc::NOTE_CRITICAL,
        data: delay.as_nanos() as isize,
        udata: std::ptr::null_mut(),
    };
    let mut result = event;

    // 队列只在渲染线程内使用，输入和输出各有一个事件
    let count = unsafe { libc::kevent(timer.as_raw_fd(), &event, 1, &mut result, 1, std::ptr::null()) };

    if count != 1 || result.flags & libc::EV_ERROR != 0 {
        thread::sleep(delay);
    }
}

fn render_main(shared: Arc<Shared>, decoder: Option<Decoder>, fps: f64) {
    #[cfg(target_os = "macos")]
    let timer = frame_timer();
    let mut last: Option<Frame> = None;
    // 按帧率的两倍轮询，帧没变时不重画也不推送，画面最多晚半帧
    let period = Duration::from_secs_f64(1.0 / (fps * 2.0).clamp(10.0, 240.0));
    let mut next = Instant::now();

    loop {
        let mut ctl = shared.ctl.lock().unwrap();

        while !ctl.closed && !ctl.playing && !ctl.refresh {
            ctl = shared.cv.wait(ctl).unwrap();
        }

        if ctl.closed {
            return;
        }

        let playing = ctl.playing;
        let refresh = std::mem::take(&mut ctl.refresh);
        let mut time = shared.position_locked(&ctl);
        let reached_end = playing && time >= shared.duration - 1e-9;

        if reached_end {
            shared.rebase(&mut ctl, Some(shared.duration), false);
            ctl.ended = true;
            time = shared.duration;
        }

        drop(ctl);

        if let Some(decoder) = &decoder {
            let started = Instant::now();
            // 恰好在末尾时取最后一刻
            let at = time.min((shared.duration - 1e-6).max(0.0));

            match decoder.request(at, Size::Exact(shared.canvas.0, shared.canvas.1)).wait() {
                Ok(frame) => {
                    {
                        let mut stats = shared.stats.lock().unwrap();

                        stats.render_total += started.elapsed().as_secs_f64() * 1000.0;
                        stats.render_count += 1;
                    }

                    let same = last.as_ref().is_some_and(|last| Arc::ptr_eq(&last.data, &frame.data));

                    if !same || refresh {
                        last = Some(frame.clone());
                        shared.publish(Frame { time: at, ..frame });
                    }
                }
                Err(error) => {
                    shared.fail(error.to_string());

                    continue;
                }
            }
        }

        if reached_end {
            shared.set_state(PlayerState::Ended);

            continue;
        }

        if playing {
            next += period;

            let now = Instant::now();

            if next < now {
                next = now;
            }

            let ctl = shared.ctl.lock().unwrap();

            if ctl.playing && !ctl.closed && !ctl.refresh && next > now {
                #[cfg(target_os = "macos")]
                if let Some(timer) = &timer {
                    drop(ctl);
                    wait_for_frame(timer, next - now);
                    continue;
                }

                let _ = shared.cv.wait_timeout(ctl, next - now).unwrap();
            }
        } else {
            next = Instant::now();
        }
    }
}

static SILENT: AtomicBool = AtomicBool::new(false);

/// 本进程的所有播放器只输出静音，播放时钟照常推进
pub fn silence() {
    SILENT.store(true, Ordering::Relaxed);
}

/// 音频线程：打开输出设备并保持流（`cpal::Stream` 不是 `Send`，只能留在这个线程里），同时负责解码填充环形缓冲
fn audio_main(shared: Arc<Shared>, ready: mpsc::SyncSender<Result<()>>) {
    let opened = open_output(&shared);
    let (stream, rate, channels) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = ready.send(Err(error));

            return;
        }
    };

    {
        let mut ring = shared.ring.lock().unwrap();

        ring.rate = rate;
        ring.channels = channels;
    }

    let _ = ready.send(Ok(()));

    let mut feeder = Feeder { reader: None, failed: false, write_time: 0.0, epoch: u64::MAX };
    let mut running = false;

    loop {
        let (closed, playing, epoch, player_rate, anchor) = {
            let mut ctl = shared.ctl.lock().unwrap();

            while !ctl.closed && !ctl.playing {
                if running {
                    let _ = stream.pause();
                    running = false;
                }

                ctl = shared.cv.wait(ctl).unwrap();
            }

            (ctl.closed, ctl.playing, ctl.epoch, ctl.rate, ctl.pos)
        };

        if closed {
            return;
        }

        if playing && !running {
            let _ = stream.play();
            running = true;
        }

        if epoch != feeder.epoch {
            feeder.reset(epoch, anchor);
        }

        let queued = {
            let ring = shared.ring.lock().unwrap();

            if ring.epoch != epoch {
                continue;
            }

            ring.buf.len() / usize::from(channels)
        };

        if queued as f64 >= AUDIO_BUFFER * f64::from(rate) {
            let ctl = shared.ctl.lock().unwrap();

            if ctl.epoch == epoch && ctl.playing && !ctl.closed {
                let _ = shared.cv.wait_timeout(ctl, Duration::from_millis(10)).unwrap();
            }

            continue;
        }

        let chunk = feeder.read(&shared, player_rate, rate, channels);
        let mut ring = shared.ring.lock().unwrap();

        if ring.epoch == epoch {
            ring.buf.extend(chunk);
        }
    }
}

/// 打开默认输出设备的流（已创建但未播放）：返回流、采样率与声道数
fn open_output(shared: &Arc<Shared>) -> Result<(cpal::Stream, u32, u16)> {
    let device = cpal::default_host().default_output_device().ok_or_else(|| Error::Audio("没有音频输出设备".into()))?;
    let supported = device.default_output_config().map_err(|error| Error::Audio(error.to_string()))?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let (rate, channels) = (config.sample_rate, config.channels);
    let shared = shared.clone();
    let stream = match format {
        SampleFormat::F32 => build_stream::<f32>(&device, config, shared),
        SampleFormat::I16 => build_stream::<i16>(&device, config, shared),
        SampleFormat::U16 => build_stream::<u16>(&device, config, shared),
        SampleFormat::I32 => build_stream::<i32>(&device, config, shared),
        SampleFormat::F64 => build_stream::<f64>(&device, config, shared),
        other => Err(Error::Audio(format!("不支持的采样格式 {other}"))),
    }?;

    Ok((stream, rate, channels))
}

fn build_stream<T>(device: &cpal::Device, config: cpal::StreamConfig, shared: Arc<Shared>) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);

    device
        .build_output_stream(
            config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                let timestamp = info.timestamp();
                let muted = SILENT.load(Ordering::Relaxed) || shared.muted.load(Ordering::Relaxed);
                let volume = if muted { 0.0 } else { f32::from_bits(shared.volume.load(Ordering::Relaxed)) };
                let mut ring = shared.ring.lock().unwrap();

                ring.latency = timestamp.playback.duration_since(timestamp.callback).as_secs_f64();

                let available = if ring.running { data.len().min(ring.buf.len() / channels * channels) } else { 0 };

                for (index, out) in data.iter_mut().enumerate() {
                    *out = if index < available { T::from_sample(ring.buf.pop_front().unwrap_or(0.0) * volume) } else { T::EQUILIBRIUM };
                }

                ring.consumed += (available / channels) as u64;
            },
            |_error| {},
            None,
        )
        .map_err(|error| Error::Audio(error.to_string()))
}

/// 按播放位置逐块解码音轨
struct Feeder {
    reader: Option<AudioReader>,
    /// 打开或解码失败，此后按静音处理
    failed: bool,
    /// 下一块起点的素材时间
    write_time: f64,
    epoch: u64,
}

impl Feeder {
    fn reset(&mut self, epoch: u64, position: f64) {
        self.reader = None;
        self.epoch = epoch;
        self.write_time = position;
    }

    fn read(&mut self, shared: &Shared, player_rate: f64, out_rate: u32, channels: u16) -> Vec<f32> {
        let length = AUDIO_CHUNK * usize::from(channels);
        let mut chunk = Vec::with_capacity(length);
        let from = self.write_time;

        self.write_time += AUDIO_CHUNK as f64 * player_rate / f64::from(out_rate);

        if !self.failed && from < shared.duration {
            if self.reader.is_none() {
                self.reader = AudioReader::open(&shared.source, out_rate, channels, player_rate)
                    .and_then(|mut reader| reader.seek(from).map(|()| reader))
                    .ok();
            }

            self.failed = !self.reader.as_mut().is_some_and(|reader| reader.read(AUDIO_CHUNK, &mut chunk).is_ok());
        }

        chunk.resize(length, 0.0);

        chunk
    }
}

/// 画面尺寸：素材的尺寸，长边不超过 `max_edge`，取偶数；没有画面时为 2 x 2
fn canvas_of(info: &MediaInfo, max_edge: u32) -> (u32, u32) {
    if !info.has_video || info.width == 0 || info.height == 0 {
        return (2, 2);
    }

    let scale = (f64::from(max_edge.max(2)) / f64::from(info.width.max(info.height))).min(1.0);
    let even = |value: u32| (((f64::from(value) * scale).round() as u32).max(2) / 2 * 2).max(2);

    (even(info.width), even(info.height))
}

#[allow(dead_code)]
fn _assert_send_sync() {
    fn check<T: Send + Sync>() {}

    check::<Player>();
    check::<crate::video::Decoder>();
}
