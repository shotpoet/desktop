//! 音频解码、重采样与波形：`AudioReader` 把素材的音轨解码并重采样成设备需要的采样率与声道数（交错 `f32`），
//! 支持定位与变速（变速按改变输出采样率实现，音调随速度变化）

use std::collections::VecDeque;

use ffmpeg::{
    ChannelLayout, ChannelLayoutMask, codec,
    format::{Sample, sample::Type as SampleType},
    frame,
    media::Type,
    software::resampling,
};
use ffmpeg_the_third as ffmpeg;

use crate::{
    error::{Error, Result},
    source::{Input, Source},
    task::{self, Pending},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct ResampleKey {
    format: Sample,
    layout: ChannelLayoutMask,
    rate: u32,
}

pub struct AudioReader {
    source: Source,
    input: Input,
    decoder: ffmpeg::decoder::Audio,
    index: usize,
    time_base: f64,
    offset: f64,
    out_channels: u16,
    /// 重采样器的输出采样率：`out_rate / speed`，按 `out_rate` 播放即得到 `speed` 倍速
    resample_rate: u32,
    resampler: Option<(ResampleKey, resampling::Context)>,
    fifo: VecDeque<f32>,
    eof_sent: bool,
    at_end: bool,
    /// 下一个输出对应的素材时间：解出首帧后据此裁掉多余的样本或补静音
    align: Option<f64>,
    skip_frames: usize,
}

fn layout_of(channels: u16) -> ChannelLayoutMask {
    ChannelLayout::default_for_channels(u32::from(channels)).mask().unwrap_or(ChannelLayoutMask::STEREO)
}

impl AudioReader {
    /// 打开素材的音轨，输出 `out_rate` 赫兹、`out_channels` 声道的交错 `f32`，`speed` 为倍速；没有音轨时返回 `Error::NoAudio`
    pub fn open(source: &Source, out_rate: u32, out_channels: u16, speed: f64) -> Result<AudioReader> {
        let (input, decoder, index, time_base, offset) = AudioReader::start(source.open()?)?;
        let speed = if speed.is_finite() && speed > 0.0 { speed } else { 1.0 };

        Ok(AudioReader {
            source: source.clone(),
            input,
            decoder,
            index,
            time_base,
            offset,
            out_channels: out_channels.max(1),
            resample_rate: ((f64::from(out_rate) / speed).round() as u32).max(1),
            resampler: None,
            fifo: VecDeque::new(),
            eof_sent: false,
            at_end: false,
            align: Some(0.0),
            skip_frames: 0,
        })
    }

    fn start(input: Input) -> Result<(Input, ffmpeg::decoder::Audio, usize, f64, f64)> {
        let stream = input.streams().best(Type::Audio).ok_or(Error::NoAudio)?;
        let index = stream.index();
        let time_base = f64::from(stream.time_base());
        let decoder = codec::context::Context::from_parameters(stream.parameters())?.decoder().audio()?;
        let start = unsafe { (*input.as_ptr()).start_time };
        let offset = if start == ffmpeg::ffi::AV_NOPTS_VALUE { 0.0 } else { start as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE) };

        Ok((input, decoder, index, time_base, offset))
    }

    fn reset(&mut self, align: f64) {
        self.resampler = None;
        self.fifo.clear();
        self.eof_sent = false;
        self.at_end = false;
        self.align = Some(align);
        self.skip_frames = 0;
    }

    /// 定位：之后读出的第一个样本对应素材时间 `time`（秒）
    pub fn seek(&mut self, time: f64) -> Result<()> {
        let time = time.max(0.0);
        let target = ((time + self.offset).max(0.0) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;

        if self.input.seek(target, ..target).is_ok() {
            self.decoder.flush();
        } else {
            let (input, decoder, index, time_base, offset) = AudioReader::start(self.source.open()?)?;

            (self.input, self.decoder, self.index, self.time_base, self.offset) = (input, decoder, index, time_base, offset);
        }

        self.reset(time);

        Ok(())
    }

    /// 读出至多 `frames` 帧（每帧 `out_channels` 个样本）追加到 `out`，返回读到的帧数；少于 `frames` 说明音轨已读完
    pub fn read(&mut self, frames: usize, out: &mut Vec<f32>) -> Result<usize> {
        let channels = usize::from(self.out_channels);

        while self.fifo.len() / channels < frames && !self.at_end {
            self.step()?;
        }

        let count = (self.fifo.len() / channels).min(frames);

        out.extend(self.fifo.drain(..count * channels));

        Ok(count)
    }

    /// 解码一帧或喂入一个数据包
    fn step(&mut self) -> Result<()> {
        let mut decoded = frame::Audio::empty();

        match self.decoder.receive_frame(&mut decoded) {
            Ok(()) => return self.process(decoded),
            Err(ffmpeg::Error::Eof) => return self.finish(),
            Err(ffmpeg::Error::Other { errno }) if errno == libc::EAGAIN => {}
            Err(error) => return Err(error.into()),
        }

        if self.eof_sent {
            return self.finish();
        }

        loop {
            let mut packet = ffmpeg::Packet::empty();

            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() == self.index => {
                    match self.decoder.send_packet(&packet) {
                        Ok(()) | Err(ffmpeg::Error::InvalidData) => {}
                        Err(ffmpeg::Error::Other { errno }) if errno == libc::EAGAIN => {}
                        Err(error) => return Err(error.into()),
                    }

                    return Ok(());
                }
                Ok(()) | Err(ffmpeg::Error::InvalidData) => {}
                Err(ffmpeg::Error::Eof) => {
                    let _ = self.decoder.send_eof();
                    self.eof_sent = true;

                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// 解码器已排空：取出重采样器里剩余的样本
    fn finish(&mut self) -> Result<()> {
        let mut rest = Vec::new();

        if let Some((key, resampler)) = self.resampler.as_mut() {
            let mono = key.layout.bits().count_ones() == 1;
            let layout = if mono { ChannelLayoutMask::MONO } else { layout_of(self.out_channels) };

            loop {
                let mut out = frame::Audio::new(Sample::F32(SampleType::Packed), 4096, layout);

                match resampler.flush(&mut out) {
                    Ok(_) if out.samples() > 0 => {
                        if mono {
                            rest.extend(
                                Self::interleaved(&out, 1)
                                    .iter()
                                    .flat_map(|sample| std::iter::repeat_n(*sample, usize::from(self.out_channels))),
                            );
                        } else {
                            rest.extend(Self::interleaved(&out, self.out_channels));
                        }
                    }
                    _ => break,
                }
            }
        }

        self.push(rest);
        self.at_end = true;

        Ok(())
    }

    fn interleaved(frame: &frame::Audio, channels: u16) -> Vec<f32> {
        let plane = frame.plane::<f32>(0);

        plane[..plane.len().min(frame.samples() * usize::from(channels))].to_vec()
    }

    fn process(&mut self, mut decoded: frame::Audio) -> Result<()> {
        // 解码器没有标明声道布局时按声道数取默认布局，否则重采样器会认为输入变了
        let known = decoded.ch_layout().mask().filter(|mask| !mask.is_empty());
        let layout = match known {
            Some(mask) => mask,
            None => {
                let mask = ChannelLayout::default_for_channels(decoded.ch_layout().channels())
                    .mask()
                    .ok_or_else(|| Error::Invalid("不支持的声道布局".into()))?;

                decoded.set_ch_layout(ChannelLayout::from_mask(mask).ok_or_else(|| Error::Invalid("不支持的声道布局".into()))?);

                mask
            }
        };
        let key = ResampleKey { format: decoded.format(), layout, rate: decoded.rate() };

        if self.resampler.as_ref().is_none_or(|(existing, _)| *existing != key) {
            // 单声道输入先重采样成单声道，再把同一路样本复制到各声道（libswresample 的单声道升声道会衰减 3 分贝）
            let out_layout = if key.layout.bits().count_ones() == 1 { ChannelLayoutMask::MONO } else { layout_of(self.out_channels) };
            let known = |mask| ChannelLayout::from_mask(mask).ok_or_else(|| Error::Invalid("不支持的声道布局".into()));
            let context = resampling::Context::get2(
                key.format,
                known(layout)?,
                key.rate,
                Sample::F32(SampleType::Packed),
                known(out_layout)?,
                self.resample_rate,
            )?;

            self.resampler = Some((key, context));
        }

        let stamp = decoded.timestamp().or(decoded.pts());
        let first = self.align.take();

        if let (Some(target), Some(stamp)) = (first, stamp) {
            let lead = stamp as f64 * self.time_base - self.offset - target;
            // 一个输出帧对应 `1 / resample_rate` 秒素材
            let frames = (lead.abs() * f64::from(self.resample_rate)).round() as usize;

            if lead > 0.0 {
                // 音轨比目标时间晚开始：补静音（上限 10 秒，避免异常时间戳撑爆内存）
                let silence = frames.min(self.resample_rate as usize * 10);

                self.fifo.extend(std::iter::repeat_n(0.0, silence * usize::from(self.out_channels)));
            } else {
                self.skip_frames = frames;
            }
        }

        let (_, resampler) = self.resampler.as_mut().unwrap();
        let delay = resampler.delay().map_or(0, |delay| delay.output.max(0) as usize);
        let capacity =
            (f64::from(decoded.samples() as u32) * f64::from(self.resample_rate) / f64::from(key.rate)).ceil() as usize + delay + 64;
        let mono = key.layout.bits().count_ones() == 1;
        let out_layout = if mono { ChannelLayoutMask::MONO } else { layout_of(self.out_channels) };
        let mut out = frame::Audio::new(Sample::F32(SampleType::Packed), capacity, out_layout);

        resampler.run(&decoded, &mut out)?;

        let samples = if mono {
            Self::interleaved(&out, 1).iter().flat_map(|sample| std::iter::repeat_n(*sample, usize::from(self.out_channels))).collect()
        } else {
            Self::interleaved(&out, self.out_channels)
        };

        self.push(samples);

        Ok(())
    }

    fn push(&mut self, samples: Vec<f32>) {
        let channels = usize::from(self.out_channels);
        let skip = (self.skip_frames * channels).min(samples.len());

        self.skip_frames -= skip / channels;
        self.fifo.extend(&samples[skip..]);
    }
}

/// 波形峰值：把音轨分成 `bins` 格，每格取绝对值的最大值（0 到 1）；没有音轨时返回 `Error::NoAudio`。
/// 内部解码并重采样到 8 kHz 单声道，视频文件也会读完整个文件
pub fn waveform(source: &Source, bins: usize) -> Result<Vec<f32>> {
    const RATE: u32 = 8000;
    /// 每 10 毫秒一个窗口
    const WINDOW: usize = (RATE / 100) as usize;

    let mut reader = AudioReader::open(source, RATE, 1, 1.0)?;
    let mut windows: Vec<f32> = Vec::new();
    let mut buffer = Vec::with_capacity(RATE as usize);

    loop {
        buffer.clear();

        if reader.read(RATE as usize, &mut buffer)? == 0 {
            break;
        }

        windows.extend(buffer.chunks(WINDOW).map(|chunk| chunk.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs())).min(1.0)));
    }

    if bins == 0 || windows.is_empty() {
        return Ok(vec![0.0; bins]);
    }

    let count = windows.len();

    Ok((0..bins)
        .map(|bin| {
            let from = (bin * count / bins).min(count - 1);
            let to = ((bin + 1) * count / bins).clamp(from + 1, count);

            windows[from..to].iter().fold(0.0f32, |peak, value| peak.max(*value))
        })
        .collect())
}

/// 在后台线程计算波形
pub fn waveform_async(source: Source, bins: usize) -> Pending<Vec<f32>> {
    task::spawn(move || waveform(&source, bins))
}
