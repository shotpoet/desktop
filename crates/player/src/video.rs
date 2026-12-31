//! 视频解码：每个 `Decoder` 句柄对应一个专用解码线程与一个保持打开的解封装器 / 解码器，
//! 句柄是 `Send + Sync` 的同步接口加通道，不依赖异步运行时；解出的画面按时间区间缓存在带 LRU 的线程安全缓存里

use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use ffmpeg::{
    codec,
    format::{Pixel, context::Input},
    frame,
    software::scaling,
};
use ffmpeg_next as ffmpeg;

use crate::{
    error::{Error, Result},
    frame::{Frame, Size},
    media::{MediaInfo, info_of, is_image_format, rotation_of, video_stream_index},
    source::Source,
    task::{Completer, Pending, channel},
};

/// 目标时间在已解码位置之前超过该秒数时重新定位到关键帧，否则继续向前解码
const SEEK_AHEAD: f64 = 3.0;

#[derive(Clone, Copy, Debug)]
pub struct DecoderOptions {
    /// 缓存的画面数量上限
    pub cache_frames: usize,
    /// 缓存的字节数上限
    pub cache_bytes: usize,
}

impl Default for DecoderOptions {
    fn default() -> Self {
        DecoderOptions { cache_frames: 24, cache_bytes: 128 << 20 }
    }
}

struct Entry {
    /// 画面显示的时间区间 `[start, end)`
    start: f64,
    end: f64,
    size: Size,
    frame: Frame,
    used: u64,
}

/// 线程安全的 LRU 画面缓存，按时间区间命中：区间内任意时刻取到同一帧
struct Cache {
    entries: Vec<Entry>,
    tick: u64,
    bytes: usize,
    options: DecoderOptions,
}

impl Cache {
    fn get(&mut self, time: f64, size: Size) -> Option<Frame> {
        self.tick += 1;

        let tick = self.tick;
        let entry = self.entries.iter_mut().find(|entry| entry.size == size && entry.start <= time && time < entry.end)?;

        entry.used = tick;

        Some(entry.frame.clone())
    }

    fn insert(&mut self, start: f64, end: f64, size: Size, frame: Frame) {
        if end <= start {
            return;
        }

        self.tick += 1;
        self.bytes += frame.data.len();

        if let Some(position) = self.entries.iter().position(|entry| entry.size == size && entry.start == start) {
            self.bytes -= self.entries.swap_remove(position).frame.data.len();
        }

        self.entries.push(Entry { start, end, size, frame, used: self.tick });

        while self.entries.len() > self.options.cache_frames.max(1) || (self.bytes > self.options.cache_bytes && self.entries.len() > 1) {
            let oldest = self.entries.iter().enumerate().min_by_key(|(_, entry)| entry.used).map(|(index, _)| index).unwrap();

            self.bytes -= self.entries.swap_remove(oldest).frame.data.len();
        }
    }
}

struct Request {
    time: f64,
    size: Size,
    reply: Completer<Frame>,
}

struct Inner {
    tx: Sender<Request>,
    cache: Arc<Mutex<Cache>>,
    info: MediaInfo,
    source: Source,
}

/// 一个素材的视频解码句柄：克隆共享同一个解码线程与缓存；所有句柄丢弃后解码线程退出
#[derive(Clone)]
pub struct Decoder {
    inner: Arc<Inner>,
}

impl Decoder {
    pub fn open(source: Source) -> Result<Decoder> {
        Decoder::open_with(source, DecoderOptions::default())
    }

    /// 打开并探测素材，阻塞到解码器就绪；URL 较慢时放进后台线程调用（或用 `task::spawn`）
    pub fn open_with(source: Source, options: DecoderOptions) -> Result<Decoder> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let cache = Arc::new(Mutex::new(Cache { entries: Vec::new(), tick: 0, bytes: 0, options }));
        let worker_cache = cache.clone();
        let worker_source = source.clone();

        thread::Builder::new()
            .name("shotpoet-video-decoder".into())
            .spawn(move || match Reader::open(worker_source) {
                Ok(reader) => {
                    let _ = ready_tx.send(Ok(reader.info.clone()));
                    serve(reader, rx, worker_cache);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                }
            })
            .map_err(|error| Error::Invalid(error.to_string()))?;

        let info = ready_rx.recv().map_err(|_| Error::Closed)??;

        Ok(Decoder { inner: Arc::new(Inner { tx, cache, info, source }) })
    }

    pub fn info(&self) -> &MediaInfo {
        &self.inner.info
    }

    pub fn source(&self) -> &Source {
        &self.inner.source
    }

    /// 精确取 `time`（素材时间，秒）显示的那一帧，长边不超过 `max_edge`；阻塞调用线程直到解出，缓存命中时立即返回
    pub fn frame_at(&self, time: f64, max_edge: u32) -> Result<Frame> {
        self.frame_sized(time, Size::MaxEdge(max_edge))
    }

    pub fn frame_sized(&self, time: f64, size: Size) -> Result<Frame> {
        self.request(time, size).wait()
    }

    /// 不阻塞地请求一帧：返回的 `Pending` 可 `.await`、`wait` 或 `try_take`，丢弃即取消；缓存命中时结果立即就绪
    pub fn request(&self, time: f64, size: Size) -> Pending<Frame> {
        let time = if time.is_finite() { time.max(0.0) } else { 0.0 };
        let (completer, pending) = channel();

        if let Some(frame) = self.inner.cache.lock().unwrap().get(time, size) {
            completer.complete(Ok(frame));

            return pending;
        }

        // 发送失败（解码线程已退出）时请求随之丢弃，`Completer` 的丢弃会给出 `Closed`
        let _ = self.inner.tx.send(Request { time, size, reply: completer });

        pending
    }

    /// 缓存里的画面数量
    pub fn cached_frames(&self) -> usize {
        self.inner.cache.lock().unwrap().entries.len()
    }
}

/// 一次性取帧：打开、取一帧、关闭；连续取帧用 `Decoder`
pub fn frame_at(source: &Source, time: f64, max_edge: u32) -> Result<Frame> {
    Decoder::open_with(source.clone(), DecoderOptions { cache_frames: 1, ..DecoderOptions::default() })?.frame_at(time, max_edge)
}

fn serve(mut reader: Reader, rx: Receiver<Request>, cache: Arc<Mutex<Cache>>) {
    while let Ok(request) = rx.recv() {
        if request.reply.cancelled() {
            continue;
        }

        // 队列里先到的请求可能已经解出了这一帧
        if let Some(frame) = cache.lock().unwrap().get(request.time, request.size) {
            request.reply.complete(Ok(frame));
            continue;
        }

        match reader.frame_at(request.time, request.size) {
            Ok((frame, start, end)) => {
                cache.lock().unwrap().insert(start, end, request.size, frame.clone());
                request.reply.complete(Ok(frame));
            }
            Err(error) => request.reply.complete(Err(error)),
        }
    }
}

struct Held {
    time: f64,
    frame: frame::Video,
}

struct Reader {
    source: Source,
    info: MediaInfo,
    input: Input,
    decoder: ffmpeg::decoder::Video,
    index: usize,
    time_base: f64,
    /// 容器的起始时间：素材时间 = 时间戳 - 起始时间
    offset: f64,
    rotation: i32,
    is_image: bool,
    /// 已定位到的位置，仅在还没有解出画面时用于判断向前解码还是重新定位
    base: f64,
    cur: Option<Held>,
    next: Option<Held>,
    /// 码流已读完且解码器已排空
    at_end: bool,
    eof_sent: bool,
    scaler: Option<(ScalerKey, scaling::Context)>,
    last_out: Option<(u64, Size, Frame)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ScalerKey {
    format: Pixel,
    width: u32,
    height: u32,
    space: i32,
    full_range: bool,
    out_width: u32,
    out_height: u32,
}

impl Reader {
    fn open(source: Source) -> Result<Reader> {
        let input = source.open()?;
        let info = info_of(&input);
        let (input, decoder, index, time_base, offset, rotation) = Reader::start(input)?;
        let is_image = is_image_format(&input);

        Ok(Reader {
            source,
            info,
            input,
            decoder,
            index,
            time_base,
            offset,
            rotation,
            is_image,
            base: 0.0,
            cur: None,
            next: None,
            at_end: false,
            eof_sent: false,
            scaler: None,
            last_out: None,
        })
    }

    #[allow(clippy::type_complexity)]
    fn start(input: Input) -> Result<(Input, ffmpeg::decoder::Video, usize, f64, f64, i32)> {
        let index = video_stream_index(&input).ok_or(Error::NoVideo)?;
        let stream = input.stream(index).ok_or(Error::NoVideo)?;
        let time_base = f64::from(stream.time_base());
        let rotation = rotation_of(&stream);
        let mut context = codec::context::Context::from_parameters(stream.parameters())?;

        // 自动选择解码线程数
        context.set_threading(codec::threading::Config::kind(codec::threading::Type::Frame));

        let decoder = context.decoder().video()?;
        let start = unsafe { (*input.as_ptr()).start_time };
        let offset = if start == ffmpeg::ffi::AV_NOPTS_VALUE { 0.0 } else { start as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE) };

        Ok((input, decoder, index, time_base, offset, rotation))
    }

    /// 重新打开素材，回到开头（不可定位的流用）
    fn reopen(&mut self) -> Result<()> {
        let (input, decoder, index, time_base, offset, rotation) = Reader::start(self.source.open()?)?;

        self.input = input;
        self.decoder = decoder;
        self.index = index;
        self.time_base = time_base;
        self.offset = offset;
        self.rotation = rotation;
        self.reset(0.0);

        Ok(())
    }

    fn reset(&mut self, base: f64) {
        self.cur = None;
        self.next = None;
        self.at_end = false;
        self.eof_sent = false;
        self.base = base;
    }

    fn seek(&mut self, time: f64) -> Result<()> {
        let target = ((time + self.offset).max(0.0) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;

        if self.input.seek(target, ..target).is_ok() {
            self.decoder.flush();
            self.reset(time);

            Ok(())
        } else {
            self.reopen()
        }
    }

    /// 解出下一帧；码流读完且排空后返回 `None`
    fn read_next(&mut self) -> Result<Option<Held>> {
        loop {
            let mut decoded = frame::Video::empty();

            match self.decoder.receive_frame(&mut decoded) {
                Ok(()) => {
                    let stamp = decoded.timestamp().or(decoded.pts());
                    let time = stamp.map_or_else(
                        || self.cur.as_ref().or(self.next.as_ref()).map_or(0.0, |held| held.time + 1.0 / self.info.fps.max(1.0)),
                        |stamp| stamp as f64 * self.time_base - self.offset,
                    );

                    return Ok(Some(Held { time, frame: decoded }));
                }
                Err(ffmpeg::Error::Eof) => return Ok(None),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::util::error::EAGAIN => {}
                Err(error) => return Err(error.into()),
            }

            if self.eof_sent {
                return Ok(None);
            }

            loop {
                let mut packet = ffmpeg::Packet::empty();

                match packet.read(&mut self.input) {
                    Ok(()) if packet.stream() == self.index => {
                        match self.decoder.send_packet(&packet) {
                            Ok(()) | Err(ffmpeg::Error::InvalidData) => {}
                            Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::util::error::EAGAIN => {}
                            Err(error) => return Err(error.into()),
                        }

                        break;
                    }
                    Ok(()) | Err(ffmpeg::Error::InvalidData) => {}
                    Err(ffmpeg::Error::Eof) => {
                        let _ = self.decoder.send_eof();
                        self.eof_sent = true;

                        break;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }

    /// 解码到 `cur.time <= time < next.time`
    fn position(&mut self, time: f64) -> Result<()> {
        let behind = self.cur.as_ref().is_some_and(|held| held.time > time);
        let decoded_to = self.next.as_ref().or(self.cur.as_ref()).map(|held| held.time);
        let far = !self.at_end && decoded_to.map_or(time > self.base + SEEK_AHEAD, |decoded| time - decoded > SEEK_AHEAD);

        if behind || far {
            self.seek(time)?;
        }

        loop {
            match &self.next {
                Some(next) if next.time <= time => self.cur = self.next.take(),
                Some(_) => break,
                None => {}
            }

            if self.next.is_none() {
                if self.at_end {
                    break;
                }

                match self.read_next()? {
                    Some(held) => self.next = Some(held),
                    None => {
                        self.at_end = true;

                        break;
                    }
                }
            }
        }

        Ok(())
    }

    /// 取 `time` 显示的画面及它的显示区间；静态图片任意时刻都是同一帧
    fn frame_at(&mut self, time: f64, size: Size) -> Result<(Frame, f64, f64)> {
        if self.is_image {
            if self.cur.is_none() {
                self.cur = Some(self.read_next()?.ok_or(Error::NoVideo)?);
            }
        } else {
            self.position(time)?;
        }

        let (held, end) = match (&self.cur, &self.next) {
            (Some(cur), next) => (cur, next.as_ref().map_or(f64::INFINITY, |next| next.time)),
            // 目标时间早于第一帧：给出第一帧，不缓存
            (None, Some(next)) => (next, next.time),
            (None, None) => return Err(Error::NoVideo),
        };
        let start = if self.is_image { f64::NEG_INFINITY } else { held.time };
        let end = if self.is_image { f64::INFINITY } else { end };
        let key = held.time.to_bits();

        if let Some((last_key, last_size, frame)) = &self.last_out
            && *last_key == key
            && *last_size == size
        {
            return Ok((frame.clone(), start, end));
        }

        let output = Self::convert(held, size, self.rotation, &mut self.scaler)?;

        self.last_out = Some((key, size, output.clone()));

        Ok((output, start, end))
    }

    fn convert(held: &Held, size: Size, rotation: i32, scaler: &mut Option<(ScalerKey, scaling::Context)>) -> Result<Frame> {
        let source = &held.frame;
        let sideways = rotation % 180 == 90;
        let (display_width, display_height) = if sideways { (source.height(), source.width()) } else { (source.width(), source.height()) };
        let (width, height) = size.resolve(display_width, display_height);
        let (scaled_width, scaled_height) = if sideways { (height, width) } else { (width, height) };

        let space = colorspace_of(source);
        let key = ScalerKey {
            format: source.format(),
            width: source.width(),
            height: source.height(),
            space,
            full_range: source.color_range() == ffmpeg::color::Range::JPEG,
            out_width: scaled_width,
            out_height: scaled_height,
        };

        if scaler.as_ref().is_none_or(|(existing, _)| *existing != key) {
            let mut context = scaling::Context::get(
                key.format,
                key.width,
                key.height,
                Pixel::RGBA,
                scaled_width,
                scaled_height,
                scaling::Flags::BILINEAR,
            )?;

            unsafe {
                let coefficients = ffmpeg::ffi::sws_getCoefficients(space);
                let default = ffmpeg::ffi::sws_getCoefficients(ffmpeg::ffi::SWS_CS_DEFAULT);

                ffmpeg::ffi::sws_setColorspaceDetails(
                    context.as_mut_ptr(),
                    coefficients,
                    i32::from(key.full_range),
                    default,
                    1,
                    0,
                    1 << 16,
                    1 << 16,
                );
            }

            *scaler = Some((key, context));
        }

        let mut rgba = frame::Video::empty();

        scaler.as_mut().unwrap().1.run(source, &mut rgba)?;

        let stride = rgba.stride(0);
        let row = scaled_width as usize * 4;
        let plane = rgba.data(0);
        let mut data = Vec::with_capacity(row * scaled_height as usize);

        for y in 0..scaled_height as usize {
            data.extend_from_slice(&plane[y * stride..y * stride + row]);
        }

        let data = match rotation {
            90 | 180 | 270 => rotate(&data, scaled_width as usize, scaled_height as usize, rotation),
            _ => data,
        };

        Ok(Frame::new(width, height, held.time, data))
    }
}

/// 对应 `SWS_CS_*` 的系数表编号；标记缺失时按画面高度猜：高清用 BT.709，其余用 BT.601。
/// RGB 图片用默认系数，与输出一侧相同，颜色不变
fn colorspace_of(frame: &frame::Video) -> i32 {
    use ffmpeg::color::Space;

    let descriptor = unsafe { ffmpeg::ffi::av_pix_fmt_desc_get(frame.format().into()) };

    if !descriptor.is_null() && unsafe { (*descriptor).flags } & ffmpeg::ffi::AV_PIX_FMT_FLAG_RGB as u64 != 0 {
        return ffmpeg::ffi::SWS_CS_DEFAULT;
    }

    match frame.color_space() {
        Space::BT709 => 1,
        Space::FCC => 4,
        Space::BT470BG | Space::SMPTE170M => 5,
        Space::SMPTE240M => 7,
        Space::BT2020NCL | Space::BT2020CL => 9,
        _ => {
            if frame.height() >= 720 {
                1
            } else {
                5
            }
        }
    }
}

/// 把 RGBA 数据顺时针旋转 90、180 或 270 度
fn rotate(data: &[u8], width: usize, height: usize, clockwise: i32) -> Vec<u8> {
    let mut out = vec![0u8; data.len()];

    for y in 0..height {
        for x in 0..width {
            let (nx, ny, nw) = match clockwise {
                90 => (height - 1 - y, x, height),
                180 => (width - 1 - x, height - 1 - y, width),
                _ => (y, width - 1 - x, height),
            };
            let from = (y * width + x) * 4;
            let to = (ny * nw + nx) * 4;

            out[to..to + 4].copy_from_slice(&data[from..from + 4]);
        }
    }

    out
}
