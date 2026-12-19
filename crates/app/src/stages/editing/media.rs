//! 片段素材的探测、缩略图条与音频波形：读取在后台线程完成，结果按文件地址缓存

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::*;
use shotpoet_player::{Frame, MediaInfo, Source, filmstrip_async, probe_async, waveform_async};

use super::EditingStage;
use crate::store::AppStore;

/// 缩略图条里的帧数与高度（像素）
const STRIP_FRAMES: usize = 12;
const STRIP_HEIGHT: u32 = 64;
/// 波形每秒的峰值数
pub const PEAKS_PER_SECOND: f64 = 50.0;

#[derive(Default)]
pub struct Entry {
    pub info: Option<MediaInfo>,
    pub info_failed: bool,
    /// 缩略图条：等距取自整个素材的帧，`strip_ratio` 为单帧的宽高比
    pub strip: Option<Vec<Arc<RenderImage>>>,
    pub strip_ratio: f32,
    pub peaks: Option<Vec<f32>>,
    requested: Requested,
}

#[derive(Default)]
struct Requested {
    info: bool,
    strip: bool,
    peaks: bool,
}

pub type MediaCache = Rc<RefCell<HashMap<String, Entry>>>;

/// RGBA 画面转成界面可画的图片（BGRA 排列）
pub fn render_image(frame: &Frame) -> Option<Arc<RenderImage>> {
    let mut data = frame.data.as_ref().clone();

    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, data)?;

    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buffer)])))
}

impl EditingStage {
    fn source_of_file(&self, path: &str, cx: &App) -> Source {
        let (url, headers) = self.store.read(cx).client.file_source(path);

        Source::url(url, headers)
    }

    /// 素材的探测结果，没有读过时在后台读取
    pub fn media_info(&mut self, path: &str, cx: &mut Context<Self>) -> Option<MediaInfo> {
        let mut cache = self.media.borrow_mut();
        let entry = cache.entry(path.to_owned()).or_default();

        if let Some(info) = entry.info.clone() {
            return Some(info);
        }

        if !entry.requested.info {
            entry.requested.info = true;
            drop(cache);

            let source = self.source_of_file(path, cx);
            let pending = probe_async(source);
            let key = path.to_owned();

            cx.spawn(async move |this, cx| {
                let result = pending.await;
                let _ = this.update(cx, |this, cx| {
                    let mut cache = this.media.borrow_mut();
                    let entry = cache.entry(key).or_default();

                    match result {
                        Ok(info) => entry.info = Some(info),
                        Err(_) => entry.info_failed = true,
                    }

                    cx.notify();
                });
            })
            .detach();
        }

        None
    }

    /// 视频素材的缩略图条，没有读过时在后台读取
    pub fn media_strip(&mut self, path: &str, cx: &mut Context<Self>) -> Option<(Vec<Arc<RenderImage>>, f32)> {
        let mut cache = self.media.borrow_mut();
        let entry = cache.entry(path.to_owned()).or_default();

        if let Some(strip) = entry.strip.clone() {
            return Some((strip, entry.strip_ratio));
        }

        if !entry.requested.strip {
            entry.requested.strip = true;
            drop(cache);

            let source = self.source_of_file(path, cx);
            let pending = filmstrip_async(source, STRIP_FRAMES, STRIP_HEIGHT);
            let key = path.to_owned();

            cx.spawn(async move |this, cx| {
                let result = pending.await;
                let _ = this.update(cx, |this, cx| {
                    if let Ok(frames) = result {
                        let ratio = frames.first().map_or(16.0 / 9.0, |frame| frame.width as f32 / frame.height.max(1) as f32);
                        let images: Vec<_> = frames.iter().filter_map(render_image).collect();

                        if !images.is_empty() {
                            let mut cache = this.media.borrow_mut();
                            let entry = cache.entry(key).or_default();

                            entry.strip = Some(images);
                            entry.strip_ratio = ratio;
                        }
                    }

                    cx.notify();
                });
            })
            .detach();
        }

        None
    }

    /// 音频波形的峰值（每秒 `PEAKS_PER_SECOND` 个），没有读过时在后台读取
    pub fn media_peaks(&mut self, path: &str, cx: &mut Context<Self>) -> Option<Vec<f32>> {
        let duration = self.media_info(path, cx)?.duration;
        let mut cache = self.media.borrow_mut();
        let entry = cache.entry(path.to_owned()).or_default();

        if let Some(peaks) = entry.peaks.clone() {
            return Some(peaks);
        }

        if !entry.requested.peaks && duration > 0.0 {
            entry.requested.peaks = true;
            drop(cache);

            let source = self.source_of_file(path, cx);
            let bins = ((duration * PEAKS_PER_SECOND) as usize).clamp(1, 36_000);
            let pending = waveform_async(source, bins);
            let key = path.to_owned();

            cx.spawn(async move |this, cx| {
                let result = pending.await;
                let _ = this.update(cx, |this, cx| {
                    let mut cache = this.media.borrow_mut();
                    let entry = cache.entry(key).or_default();

                    entry.peaks = Some(result.map_or_else(
                        |_| Vec::new(),
                        |mut peaks| {
                            // 按整段的最大峰值放大，音量小的文件也能看出起伏
                            let loudest = peaks.iter().fold(0.0f32, |top, value| top.max(*value));

                            if loudest > 0.0 {
                                peaks.iter_mut().for_each(|value| *value /= loudest);
                            }

                            peaks
                        },
                    ));
                    cx.notify();
                });
            })
            .detach();
        }

        None
    }
}

/// 素材文件的地址：片段的素材在工作台里的原文件
pub fn file_of(store: &AppStore, item: &shotpoet_editor::Item) -> Option<String> {
    store.board.as_ref().and_then(|board| board.source_file(item))
}
