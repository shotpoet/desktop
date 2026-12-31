//! 把时间线翻译成 ffmpeg 的 `filter_complex`：
//! - 主轨每个片段先各自合成成片尺寸的画面，再按布局用 `xfade` 接转场、用 `concat` 接硬切；
//! - 非主轨的视频、图片与文字（渲染成 PNG）按轨道自下而上用 `overlay` 叠在主轨上；
//! - 声音每个片段各自变速、调音量与淡入淡出后用 `adelay` 摆到时间线上，与静音底一起 `amix`。
//!
//! 片段内的关键帧时间相对片段起点：片段的画面先在片段自己的时间里（从 0 开始）处理，最后才平移到时间线上叠加，
//! 缩放与旋转用片段内的时间 `t`，叠加位置用时间线上的时间 `t - 起点`

use std::collections::HashMap;
use std::path::Path;

use shotpoet_editor::{
    ColorAdjust, Grade, Item, Layout, Placement, SourceKind, TextAnimation, TextStyle, Timeline, Track, TrackKind, Transition,
    TransitionKind, edge_length, source_span, speed_of,
};

use crate::color;
use crate::error::ExportError;
use crate::expr::{Ex, keyframes, num};
use crate::source::Source;
use crate::text::{self, FontBook};
use crate::transition::{self, reversed, xfade};

pub struct Params {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// 滤镜图与它的输入
#[derive(Debug)]
pub struct Plan {
    /// 每个输入的命令行参数（含 `-i 路径`），顺序即输入序号
    pub inputs: Vec<Vec<String>>,
    /// 视频部分的各句滤镜，输出标签 `[vout]`
    pub video: Vec<String>,
    /// 音频部分的各句滤镜，输出标签 `[mix]`
    pub audio: Vec<String>,
    /// 有片段真的发声（响度统一才有意义）
    pub audible: bool,
    pub duration: f64,
    /// 降级处理与不支持的特性
    pub warnings: Vec<String>,
}

impl Plan {
    /// 完整的 `filter_complex`：`tail` 为接在 `[mix]` 后面的音频滤镜（响度统一），输出标签 `[vout]` 与 `[aout]`
    pub fn filter_complex(&self, tail: Option<&str>) -> String {
        let mut parts = self.video.clone();

        parts.extend(self.audio.iter().cloned());
        parts.push(format!("[mix]{}[aout]", tail.unwrap_or("anull")));

        parts.join(";\n")
    }

    /// 只有声音的滤镜图，响度测量用
    pub fn audio_complex(&self, tail: &str) -> String {
        let mut parts = self.audio.clone();

        parts.push(format!("[mix]{tail}[aout]"));

        parts.join(";\n")
    }
}

/// 黑场与白场转场经过的颜色，其余转场为 `None`
fn dip_color(kind: TransitionKind) -> Option<&'static str> {
    match kind {
        TransitionKind::Black => Some("black"),
        TransitionKind::White => Some("white"),
        _ => None,
    }
}

/// 只改变明暗或不透明度、不改变形状的转场，片段开头与结尾按渐变处理
fn dissolves(kind: TransitionKind) -> bool {
    matches!(kind, TransitionKind::Fade | TransitionKind::Black | TransitionKind::White)
}

#[derive(Clone, Copy, PartialEq)]
enum Fit {
    Contain,
    Cover,
    /// 按素材的像素尺寸（文字）
    None,
}

/// 片段的画面参数：位置、缩放、旋转与不透明度（含关键帧）
struct Geo {
    x: Ex,
    y: Ex,
    scale: Ex,
    rotation: Ex,
    opacity: Ex,
    flip_x: bool,
    flip_y: bool,
}

impl Geo {
    fn of(item: &Item) -> Self {
        let base = item.transform.unwrap_or(shotpoet_editor::Transform::IDENTITY);
        let frames = |name: &str| item.keyframes.as_ref().and_then(|map| map.get(name)).map(Vec::as_slice);

        Geo {
            x: keyframes(frames("x"), base.x),
            y: keyframes(frames("y"), base.y),
            scale: keyframes(frames("scale"), base.scale),
            rotation: keyframes(frames("rotation"), base.rotation),
            opacity: keyframes(frames("opacity"), item.opacity.unwrap_or(1.0)),
            flip_x: base.flip_x == Some(true),
            flip_y: base.flip_y == Some(true),
        }
    }

    fn image_zoom(&mut self, item: &Item, kind: SourceKind, length: f64) {
        let (from, to) = item.zoom_range();
        if kind == SourceKind::Image && (from != 1.0 || to != 1.0) {
            self.scale = self.scale.mul(&Ex::Dyn(format!("({}+({})*@/{})", num(from), num(to - from), num(length.max(1e-6)))));
        }
    }

    /// 画面不动、不缩放、不透明
    fn is_identity(&self) -> bool {
        self.x == Ex::Const(0.0)
            && self.y == Ex::Const(0.0)
            && self.scale == Ex::Const(1.0)
            && self.rotation == Ex::Const(0.0)
            && self.opacity == Ex::Const(1.0)
            && !self.flip_x
            && !self.flip_y
    }
}

/// 文字入场与出场动画折算出的缩放、纵向位移（画面高度的比例）与淡入淡出时长
#[derive(Default)]
struct Motion {
    scale: Option<Ex>,
    dy: Option<Ex>,
    fade_in: f64,
    fade_out: f64,
}

pub struct Builder<'a> {
    timeline: &'a Timeline,
    layout: &'a Layout,
    sources: &'a HashMap<String, Source>,
    params: &'a Params,
    workdir: &'a Path,
    inputs: Vec<Vec<String>>,
    input_of: HashMap<String, usize>,
    video: Vec<String>,
    audio: Vec<String>,
    counter: usize,
    warnings: Vec<String>,
    fonts: Option<FontBook>,
    audible: bool,
}

pub fn build(
    timeline: &Timeline,
    layout: &Layout,
    sources: &HashMap<String, Source>,
    params: &Params,
    workdir: &Path,
) -> Result<Plan, ExportError> {
    let mut builder = Builder {
        timeline,
        layout,
        sources,
        params,
        workdir,
        inputs: Vec::new(),
        input_of: HashMap::new(),
        video: Vec::new(),
        audio: Vec::new(),
        counter: 0,
        warnings: Vec::new(),
        fonts: None,
        audible: false,
    };

    builder.compose_video()?;
    builder.compose_audio();
    builder.warnings.sort();
    builder.warnings.dedup();

    Ok(Plan {
        inputs: builder.inputs,
        video: builder.video,
        audio: builder.audio,
        audible: builder.audible,
        duration: layout.duration,
        warnings: builder.warnings,
    })
}

impl Builder<'_> {
    fn label(&mut self, prefix: &str) -> String {
        self.counter += 1;

        format!("{prefix}{}", self.counter)
    }

    fn size(&self) -> String {
        format!("{}x{}", self.params.width, self.params.height)
    }

    /// 一句滤镜：多个输入标签进、一个输出标签出
    fn join(&mut self, inputs: &[&str], filters: &str) -> String {
        let out = self.label("v");
        let heads: String = inputs.iter().map(|label| format!("[{label}]")).collect();

        self.video.push(format!("{heads}{filters}[{out}]"));

        out
    }

    fn step(&mut self, input: &str, filters: &str) -> String {
        self.join(&[input], filters)
    }

    /// 纯色源：黑场或白场
    fn blank(&mut self, color: &str, length: f64) -> String {
        let out = self.label("v");
        let line = format!("color=c={color}:s={}:r={}:d={}[{out}]", self.size(), self.params.fps, num(length));

        self.video.push(line);

        out
    }

    /// 片段的输入序号：同一个片段的画面与声音共用一个输入
    fn input(&mut self, item: &Item, source: &Source, length: f64) -> usize {
        if let Some(index) = self.input_of.get(&item.key) {
            return *index;
        }

        let path = source.path.to_string_lossy().into_owned();
        let args: Vec<String> = if source.info.kind == SourceKind::Image {
            ["-loop", "1", "-framerate", &self.params.fps.to_string(), "-t", &num(length), "-i", &path].map(str::to_owned).into()
        } else {
            let (start, end) = source_span(item, Some(&source.info));
            let mut args: Vec<String> = Vec::new();

            if start > 0.0 {
                args.extend(["-ss".to_owned(), num(start)]);
            }

            args.extend(["-t".to_owned(), num((end - start).max(0.0)), "-i".to_owned(), path]);

            args
        };

        self.inputs.push(args);
        self.input_of.insert(item.key.clone(), self.inputs.len() - 1);

        self.inputs.len() - 1
    }

    // ---------- 视频 ----------

    fn compose_video(&mut self) -> Result<(), ExportError> {
        let fps = f64::from(self.params.fps);
        let duration = self.layout.duration;
        let mut base = self.compose_main()?;

        // 主轨比总时长短时后面补黑场
        let main_end = self.timeline.main_track().map_or(0.0, |track| {
            track
                .items
                .iter()
                .filter_map(|item| self.layout.placements.get(&item.key))
                .map(|place| place.start + place.length)
                .fold(0.0, f64::max)
        });

        if base.is_none() {
            base = Some(self.blank("black", duration));
        } else if duration - main_end > 0.5 / fps {
            let label = base.take().unwrap();

            base = Some(self.step(&label, &format!("tpad=stop_mode=add:stop_duration={}:color=black", num(duration - main_end))));
        }

        let mut base = base.unwrap();

        // 其余轨道自下而上叠在主轨上：轨道序号大的在下
        for track in self.timeline.tracks.iter().rev() {
            if track.is_main() || track.hidden == Some(true) || !matches!(track.kind, TrackKind::Video | TrackKind::Text) {
                continue;
            }

            for item in &track.items {
                if let Some(place) = self.layout.placements.get(&item.key).copied() {
                    base = self.overlay_item(base, track, item, &place)?;
                }
            }
        }

        self.video.push(format!("[{base}]format=yuv420p[vout]"));

        Ok(())
    }

    /// 主轨：每个片段合成成画面，转场处 `xfade`，硬切处 `concat`；主轨隐藏或没有片段时为 `None`
    fn compose_main(&mut self) -> Result<Option<String>, ExportError> {
        let Some(track) = self.timeline.main_track().filter(|track| track.hidden != Some(true)) else { return Ok(None) };
        let fps = f64::from(self.params.fps);
        // 片段与后一段的转场，重叠不足一帧时按硬切
        let join =
            |item: &Item, place: &Placement| item.transition.map(|found| (found.kind, place.overlap)).filter(|found| found.1 >= 1.0 / fps);
        let mut groups: Vec<String> = Vec::new();
        let mut current: Option<(String, f64)> = None;
        let mut incoming: Option<(TransitionKind, f64)> = None;

        for (index, item) in track.items.iter().enumerate() {
            let Some(place) = self.layout.placements.get(&item.key).copied().filter(|place| place.length > 0.0) else { continue };
            let outgoing = join(item, &place);
            let segment = self.main_segment(track, index, item, &place, incoming, outgoing)?;

            current = match (current.take(), incoming) {
                (Some((label, group_start)), Some((kind, span))) => {
                    let (w, h) = (self.params.width, self.params.height);
                    // 黑场与白场：前段已淡出、后段已去掉转场的前一半并淡入，在转场中点换段
                    let (span, offset) = if dip_color(kind).is_some() { (1.0 / fps, span / 2.0) } else { (span, 0.0) };
                    let filter = format!(
                        "xfade=transition={}:duration={}:offset={}",
                        xfade(kind, w, h, false, None),
                        num(span),
                        num(place.start - group_start + offset)
                    );

                    Some((self.join(&[&label, &segment], &filter), group_start))
                }
                (Some((label, _)), _) => {
                    groups.push(label);

                    Some((segment, place.start))
                }
                (None, _) => Some((segment, place.start)),
            };
            incoming = outgoing;
        }

        if let Some((label, _)) = current {
            groups.push(label);
        }

        Ok(match groups.len() {
            0 => None,
            1 => groups.pop(),
            count => {
                let refs: Vec<&str> = groups.iter().map(String::as_str).collect();

                Some(self.join(&refs, &format!("concat=n={count}:v=1:a=0")))
            }
        })
    }

    /// 主轨的一个片段：合成成片尺寸的画面，补足或截齐到时间线上的长度，再加上片头与片尾；
    /// `incoming`、`outgoing` 为与前一段、后一段的转场，黑场、白场与缩放先在片段自己的画面上处理
    fn main_segment(
        &mut self,
        track: &Track,
        index: usize,
        item: &Item,
        place: &Placement,
        incoming: Option<(TransitionKind, f64)>,
        outgoing: Option<(TransitionKind, f64)>,
    ) -> Result<String, ExportError> {
        let length = place.length;
        let source =
            self.sources.get(&item.key).filter(|source| matches!(source.info.kind, SourceKind::Video | SourceKind::Image)).cloned();
        let picture = match &source {
            Some(source) => self.main_picture(item, source, length)?,
            // 没有画面的片段（音频文件、缺素材）以黑场占位，保持时间线不错位
            None => self.blank("black", length),
        };
        let fps = self.params.fps;
        let mut label = self.step(
            &picture,
            &format!(
                "format=yuv420p,setsar=1,fps={fps},tpad=stop_mode=clone:stop_duration=0.5,trim=duration={},setpts=PTS-STARTPTS",
                num(length)
            ),
        );

        if index == 0 {
            label = self.edge(label, track.intro, length, true, false);
        }

        if index + 1 == track.items.len() {
            label = self.edge(label, track.outro, length, false, false);
        }

        if let Some((kind, span)) = outgoing {
            if let Some(color) = dip_color(kind) {
                label = self.step(&label, &format!("fade=t=out:st={}:d={}:color={color}", num(length - span), num(span / 2.0)));
            } else if kind == TransitionKind::Zoom {
                label = self.magnify(label, &format!("(t-{})/{}", num(length - span), num(span)), length, false);
            }
        }

        if let Some((color, half)) = incoming.and_then(|(kind, span)| Some((dip_color(kind)?, num(span / 2.0)))) {
            label = self.step(&label, &format!("trim=start={half},setpts=PTS-STARTPTS,fade=t=in:st=0:d={half}:color={color}"));
        }

        Ok(label)
    }

    /// 以画面中心为原点放大：`progress` 为 0 到 1 的表达式（超出时取两端）
    fn magnify(&mut self, label: String, progress: &str, length: f64, layered: bool) -> String {
        let (w, h) = (self.params.width, self.params.height);
        let size = |edge: u32| format!("2*round({edge}*(1+{}*clip({progress},0,1))/2)", num(transition::ZOOM));
        let scaled = self.step(&label, &format!("scale=w='{}':h='{}':eval=frame", size(w), size(h)));
        let base = if layered { self.clear(length) } else { self.blank("black", length) };

        self.join(&[&base, &scaled], "overlay=x='(main_w-overlay_w)/2':y='(main_h-overlay_h)/2':format=auto:shortest=1")
    }

    /// 透明的整幅画面
    fn clear(&mut self, length: f64) -> String {
        let blank = self.blank("black@0", length);

        self.step(&blank, "format=rgba")
    }

    /// 片段开头或结尾的转场：主轨的叠化、黑场与白场用 `fade` 从纯色进出，其余转场用 `xfade` 与空白衔接；
    /// `layered` 为整幅的叠加画面，空白是透明的，主轨的空白是黑场
    fn edge(&mut self, label: String, transition: Option<Transition>, length: f64, entering: bool, layered: bool) -> String {
        let Some(transition) = transition else { return label };
        let span = edge_length(Some(transition), length);

        if span <= 0.0 {
            return label;
        }

        let kind = transition.kind;

        if dissolves(kind) {
            if layered {
                return self.step(&label, &alpha_fade(entering, span, length));
            }

            let color = dip_color(kind).unwrap_or("black");
            let line = if entering {
                format!("fade=t=in:st=0:d={}:color={color}", num(span))
            } else {
                format!("fade=t=out:st={}:d={}:color={color}", num(length - span), num(span))
            };

            return self.step(&label, &line);
        }

        let mut label = label;

        if kind == TransitionKind::Zoom {
            let progress = if entering { format!("1-t/{}", num(span)) } else { format!("(t-{})/{}", num(length - span), num(span)) };

            label = self.magnify(label, &progress, length, layered);
        }

        let mut blank = if layered { self.clear(span) } else { self.blank("black", span) };

        if layered {
            label = self.step(&label, "format=gbrap");
            blank = self.step(&blank, "format=gbrap");
        }

        let solid = layered.then_some(if entering { 'B' } else { 'A' });
        let name = xfade(kind, self.params.width, self.params.height, reversed(kind, entering), solid);

        if entering {
            self.join(&[&blank, &label], &format!("xfade=transition={name}:duration={}:offset=0", num(span)))
        } else {
            self.join(&[&label, &blank], &format!("xfade=transition={name}:duration={}:offset={}", num(span), num(length - span)))
        }
    }

    /// 视频与图片的预处理：入点、速度、统一帧率；返回处理后的标签
    fn prepare(&mut self, item: &Item, source: &Source, length: f64) -> String {
        let input = self.input(item, source, length);
        let fps = self.params.fps;
        let filters = if source.info.kind == SourceKind::Image {
            format!("setpts=PTS-STARTPTS,fps={fps},setsar=1,trim=duration={}", num(length))
        } else {
            let (start, end) = source_span(item, Some(&source.info));

            format!("trim=duration={},setpts=(PTS-STARTPTS)/{},fps={fps},setsar=1", num(end - start), num(speed_of(item)))
        };

        self.step(&format!("{input}:v"), &filters)
    }

    /// 调色：写一张查找表，用 `lut3d` 套用
    fn color(&mut self, label: String, color: Option<&ColorAdjust>) -> Result<String, ExportError> {
        let Some(grade) = color.and_then(Grade::of) else { return Ok(label) };
        let path = self.workdir.join(format!("grade-{}.cube", self.counter));

        std::fs::write(&path, color::cube(&grade))?;

        Ok(self.step(&label, &format!("lut3d=file={}", color::escape(&path))))
    }

    /// 主轨片段的画面：不动不缩放的直接铺满（完整显示时背景为同一画面放大模糊），其余按画面参数叠在背景上
    fn main_picture(&mut self, item: &Item, source: &Source, length: f64) -> Result<String, ExportError> {
        let (w, h) = (self.params.width, self.params.height);
        let prepared = self.prepare(item, source, length);
        let cur = self.color(prepared, item.color.as_ref())?;
        let fit = if item.fit.as_deref() == Some("cover") { Fit::Cover } else { Fit::Contain };
        let mut geo = Geo::of(item);

        geo.image_zoom(item, source.info.kind, length);

        let crop = item.crop.filter(|crop| crop.left != 0.0 || crop.top != 0.0 || crop.right != 0.0 || crop.bottom != 0.0);

        if geo.is_identity() && crop.is_none() {
            if fit == Fit::Cover {
                return Ok(self.step(&cur, &format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")));
            }

            // 画幅与成片一致时不需要背景
            let (sw, sh) = (f64::from(source.info.width), f64::from(source.info.height));

            if sw > 0.0 && sh > 0.0 && (sw / sh - f64::from(w) / f64::from(h)).abs() < 0.002 {
                return Ok(self.step(&cur, &format!("scale={w}:{h}")));
            }

            let (bg_src, fg_src) = (self.label("v"), self.label("v"));

            self.video.push(format!("[{cur}]split=2[{bg_src}][{fg_src}]"));

            let bg = self.blurred(&bg_src);
            let fg = self.step(&fg_src, &format!("scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2"));

            return Ok(self.join(&[&bg, &fg], "overlay=x='(main_w-overlay_w)/2':y='(main_h-overlay_h)/2':shortest=1"));
        }

        let opaque = geo.opacity == Ex::Const(1.0);
        let (background, picture) = if fit == Fit::Contain {
            let (bg_src, fg_src) = (self.label("v"), self.label("v"));

            self.video.push(format!("[{cur}]split=2[{bg_src}][{fg_src}]"));

            (Some(self.blurred(&bg_src)), fg_src)
        } else {
            (None, cur)
        };
        let filters = self.picture_filters(&geo, crop, fit, Vec::new());
        let fg = self.step(&picture, &filters.join(","));
        let pos = overlay_position(&geo, w, h, "t");

        // 背景要随不透明度一起变淡，所以不透明度不为 1 时背景与画面分别叠在黑场上
        Ok(match (background, opaque) {
            (Some(bg), true) => self.join(&[&bg, &fg], &format!("overlay={pos}:shortest=1")),
            (bg, _) => {
                let mut base = self.blank("black", length);

                if let Some(bg) = bg {
                    let faded = self.step(&bg, &format!("format=rgba,{}", opacity_filter(&geo.opacity)));

                    base = self.join(&[&base, &faded], "overlay=shortest=1");
                }

                self.join(&[&base, &fg], &format!("overlay={pos}:shortest=1"))
            }
        })
    }

    /// 完整显示时的背景：画面铺满后缩到约 1/12 大小，模糊，再放大铺满成片
    fn blurred(&mut self, label: &str) -> String {
        let (w, h) = (self.params.width, self.params.height);
        let even = |value: u32| (value / 24).max(1) * 2;
        let (sw, sh) = (even(w), even(h));

        self.step(
            label,
            &format!(
                "scale={sw}:{sh}:force_original_aspect_ratio=increase,crop={sw}:{sh},gblur=sigma=1.8,scale={w}:{h}:flags=bilinear,setsar=1"
            ),
        )
    }

    /// 前景的滤镜链：裁切、翻转、适配画幅、旋转、不透明度、淡入淡出与缩放动画
    fn picture_filters(&self, geo: &Geo, crop: Option<shotpoet_editor::Crop>, fit: Fit, fades: Vec<String>) -> Vec<String> {
        let (w, h) = (self.params.width, self.params.height);
        let mut filters = vec!["format=rgba".to_owned()];

        if let Some(crop) = crop {
            let (kw, kh) = (1.0 - crop.left - crop.right, 1.0 - crop.top - crop.bottom);

            filters.push(format!("crop=w='iw*{}':h='ih*{}':x='iw*{}':y='ih*{}'", num(kw), num(kh), num(crop.left), num(crop.top)));
        }

        if geo.flip_x {
            filters.push("hflip".into());
        }

        if geo.flip_y {
            filters.push("vflip".into());
        }

        let mut base = match fit {
            Fit::Contain => Some(format!("min({w}/iw,{h}/ih)")),
            Fit::Cover => Some(format!("max({w}/iw,{h}/ih)")),
            Fit::None => None,
        };

        // 适配倍率按旋转前的画幅计算，无旋转时与缩放动画合并
        if geo.scale.is_const() {
            if base.is_some() || geo.scale != Ex::Const(1.0) {
                filters.push(scale_filter(base.take(), &geo.scale));
            }
        } else if geo.rotation != Ex::Const(0.0)
            && let Some(fit) = base.take()
        {
            filters.push(scale_filter(Some(fit), &Ex::Const(1.0)));
        }

        match geo.rotation.as_const() {
            Some(0.0) => {}
            Some(degrees) => {
                let radians = num(degrees * std::f64::consts::PI / 180.0);

                filters.push(format!("rotate=a={radians}:ow='rotw({radians})':oh='roth({radians})':c=black@0"));
            }
            None => filters
                .push(format!("rotate=a='({})*PI/180':ow='ceil(hypot(iw,ih))':oh='ceil(hypot(iw,ih))':c=black@0", geo.rotation.text("t"))),
        }

        if geo.opacity != Ex::Const(1.0) {
            filters.push(opacity_filter(&geo.opacity));
        }

        filters.extend(fades);

        // 旋转和透明度滤镜要求固定帧尺寸，逐帧缩放紧邻叠加步骤
        if !geo.scale.is_const() {
            filters.push(scale_filter(base, &geo.scale));
        }

        filters
    }

    /// 叠加轨的一个片段：视频、图片或文字
    fn overlay_item(&mut self, base: String, track: &Track, item: &Item, place: &Placement) -> Result<String, ExportError> {
        let length = place.length;

        if length <= 0.0 {
            return Ok(base);
        }

        let (w, h) = (self.params.width, self.params.height);
        let mut geo = Geo::of(item);
        let mut motion = Motion::default();
        let (mut cur, fit) = if item.text.is_some() && !item.has_source() {
            if let Some(animation) = &item.animation {
                motion = self.text_motion(animation, length);
            }

            let Some(label) = self.text_input(item, length)? else { return Ok(base) };

            (label, Fit::None)
        } else {
            let Some(source) =
                self.sources.get(&item.key).filter(|source| matches!(source.info.kind, SourceKind::Video | SourceKind::Image)).cloned()
            else {
                return Ok(base);
            };

            if track.kind != TrackKind::Video {
                return Ok(base);
            }

            let prepared = self.prepare(item, &source, length);
            let cur = self.color(prepared, item.color.as_ref())?;

            geo.image_zoom(item, source.info.kind, length);

            (cur, if item.fit.as_deref() == Some("cover") { Fit::Cover } else { Fit::Contain })
        };

        if let Some(scale) = &motion.scale {
            geo.scale = geo.scale.mul(scale);
        }

        if let Some(dy) = &motion.dy {
            geo.y = geo.y.add(dy);
        }

        if geo.opacity.as_const().is_some_and(|opacity| opacity <= 0.0) {
            return Ok(base);
        }

        let crop = item.crop.filter(|crop| crop.left != 0.0 || crop.top != 0.0 || crop.right != 0.0 || crop.bottom != 0.0);
        // 入场与出场：叠加画面从透明进出，渐变直接作用于画面，其余形状在整幅画面上做
        let edges = [(item.enter, true), (item.exit, false)].map(|(transition, entering)| {
            (transition.filter(|_| track.kind == TrackKind::Video && edge_length(transition, length) > 0.0), entering)
        });
        let shaped = edges.iter().any(|(transition, _)| transition.is_some_and(|found| !dissolves(found.kind)));
        let mut fades: Vec<String> = Vec::new();

        if !shaped {
            fades.extend(
                edges
                    .iter()
                    .filter(|edge| edge.0.is_some())
                    .map(|(found, entering)| alpha_fade(*entering, edge_length(*found, length), length)),
            );
        }

        if motion.fade_in > 0.0 {
            fades.push(alpha_fade(true, motion.fade_in, length));
        }

        if motion.fade_out > 0.0 {
            fades.push(alpha_fade(false, motion.fade_out, length));
        }

        let mut filters = self.picture_filters(&geo, crop, fit, fades);

        if shaped {
            let picture = self.step(&cur, &filters.join(","));
            let canvas = self.clear(length);
            let position = overlay_position(&geo, w, h, "t");

            cur = self.join(&[&canvas, &picture], &format!("overlay={position}:shortest=1:format=auto"));

            for (transition, entering) in edges {
                cur = self.edge(cur, transition, length, entering, true);
            }

            cur = self.step(&cur, &format!("setpts=PTS+{}/TB", num(place.start)));

            return Ok(self.join(&[&base, &cur], "overlay=x=0:y=0:eof_action=pass:repeatlast=0:format=auto"));
        }

        filters.push(format!("setpts=PTS+{}/TB", num(place.start)));
        cur = self.step(&cur, &filters.join(","));

        let var = format!("(t-{})", num(place.start));
        let position = overlay_position(&geo, w, h, &var);

        Ok(self.join(&[&base, &cur], &format!("overlay={position}:eof_action=pass:repeatlast=0:format=auto")))
    }

    /// 文字画成图片作为输入，内容为空时为 `None`；打字机入场为逐步显示的一组图片，停在完整的文字上
    fn text_input(&mut self, item: &Item, length: f64) -> Result<Option<String>, ExportError> {
        let style = item.style.clone().unwrap_or_else(default_text_style);
        let text = item.text.clone().unwrap_or_default();

        if text.trim().is_empty() {
            return Ok(None);
        }

        let (width, height, fps) = (self.params.width, self.params.height, self.params.fps);
        let total = text.chars().count();
        let typing =
            item.animation.as_ref().filter(|animation| animation.enter == "typewriter").map(|animation| motion_length(animation, length));
        // 每一步多显示几个字，步数不超过这段时间的帧数
        let steps = typing.map_or(0, |span| total.min((span * f64::from(fps)).ceil() as usize));
        let index = self.inputs.len();
        let fonts = self.fonts.get_or_insert_with(FontBook::load);

        for step in 0..=steps {
            let shown = (total * step).checked_div(steps).unwrap_or(total);
            let Some(image) = text::render_shown(fonts, &text, &style, width, height, shown)? else { return Ok(None) };

            image
                .save(self.workdir.join(format!("text-{index}-{step:05}.png")))
                .map_err(|error| ExportError::Io(std::io::Error::other(error)))?;
        }

        let filters = match typing {
            Some(span) => {
                let path = self.workdir.join(format!("text-{index}-%05d.png")).to_string_lossy().into_owned();
                let rate = format!("{}/{}", steps * 1000, (span * 1000.0).round());

                self.inputs.push(["-framerate", &rate, "-i", &path].map(str::to_owned).into());

                format!("fps={fps}:round=up,tpad=stop_mode=clone:stop_duration={}", num(length))
            }
            None => {
                let path = self.workdir.join(format!("text-{index}-00000.png")).to_string_lossy().into_owned();

                self.inputs.push(["-loop", "1", "-framerate", &fps.to_string(), "-t", &num(length), "-i", &path].map(str::to_owned).into());

                format!("fps={fps}")
            }
        };

        Ok(Some(self.step(&format!("{index}:v"), &format!("{filters},setsar=1,trim=duration={}", num(length)))))
    }

    /// 文字的入场与出场动画：`fade`、`rise`、`zoom`、`pop` 折算成表达式与淡入淡出；`typewriter` 入场在 `text_input` 里处理，出场为淡出
    fn text_motion(&mut self, animation: &TextAnimation, length: f64) -> Motion {
        let duration = motion_length(animation, length);
        let mut motion = Motion::default();
        let mut warnings: Vec<String> = Vec::new();

        for (kind, entering) in [(animation.enter.as_str(), true), (animation.out.as_str(), false)] {
            // 进度 p 为 0 到 1，只在入场的头 `duration` 秒或出场的末 `duration` 秒里生效
            let (progress, within) = if entering {
                (format!("(@/{})", num(duration)), format!("lt(@,{})", num(duration)))
            } else {
                (format!("(({}-@)/{})", num(length), num(duration)), format!("gt(@,{})", num(length - duration)))
            };
            let mut fade = duration;
            let mut multiply = |ex: Ex| motion.scale = Some(motion.scale.take().map_or(ex.clone(), |scale| scale.mul(&ex)));

            match kind {
                "" | "none" => continue,
                "fade" => {}
                "rise" => {
                    let sign = if entering { "" } else { "-" };
                    let shift = Ex::Dyn(format!("{sign}if({within},0.04*pow(1-{progress},3),0)"));

                    motion.dy = Some(motion.dy.take().map_or(shift.clone(), |dy| dy.add(&shift)));
                }
                "zoom" => multiply(Ex::Dyn(format!("if({within},0.6+0.4*(1-pow(1-{progress},3)),1)"))),
                "pop" => {
                    multiply(Ex::Dyn(format!(
                        "if({within},if(lt({progress},0.7),0.5+0.62*{progress}/0.7,1.12-0.12*({progress}-0.7)/0.3),1)"
                    )));
                    fade = duration / 3.0;
                }
                "typewriter" if entering => continue,
                "typewriter" => {}
                other => {
                    warnings.push(format!("text animation {other} is not supported"));

                    continue;
                }
            }

            if entering {
                motion.fade_in = fade;
            } else {
                motion.fade_out = fade;
            }
        }

        self.warnings.extend(warnings);

        motion
    }

    // ---------- 声音 ----------

    fn compose_audio(&mut self) {
        let duration = self.layout.duration;
        let mut labels: Vec<String> = vec!["a0".into()];

        self.audio.push(format!("anullsrc=r=48000:cl=stereo:d={}[a0]", num(duration)));

        for track in &self.timeline.tracks {
            if track.muted == Some(true) || track.kind == TrackKind::Text {
                continue;
            }

            for (index, item) in track.items.iter().enumerate() {
                let Some(place) = self.layout.placements.get(&item.key).copied().filter(|place| place.length > 0.0) else { continue };
                let Some(source) = self
                    .sources
                    .get(&item.key)
                    .filter(|source| source.has_audio && matches!(source.info.kind, SourceKind::Video | SourceKind::Audio))
                    .cloned()
                else {
                    continue;
                };

                if item.muted == Some(true) {
                    continue;
                }

                let input = self.input(item, &source, place.length);
                let length = place.length;
                let (start, end) = source_span(item, Some(&source.info));
                let mut filters = vec![
                    "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo".to_owned(),
                    format!("atrim=duration={}", num(end - start)),
                    "asetpts=PTS-STARTPTS".to_owned(),
                ];

                filters.extend(tempo_filters(speed_of(item)));
                filters.push(format!("atrim=duration={}", num(length)));
                filters.push("asetpts=PTS-STARTPTS".into());

                let frames = item.keyframes.as_ref().and_then(|map| map.get("volume")).map(Vec::as_slice);

                match keyframes(frames, item.volume.unwrap_or(1.0)) {
                    Ex::Const(volume) if (volume - 1.0).abs() > 1e-9 => filters.push(format!("volume={}", num(volume.max(0.0)))),
                    Ex::Const(_) => {}
                    expr => filters.push(format!("volume='max(0,{})':eval=frame", expr.text("t"))),
                }

                // 片段自己的淡入淡出，加上主轨转场、片头与片尾处的渐强渐弱（线性）
                let (mut cross_in, mut cross_out) = (0.0_f64, 0.0_f64);

                if track.is_main() {
                    if index > 0 {
                        cross_in = self.layout.placements.get(&track.items[index - 1].key).map_or(0.0, |before| before.overlap);
                    }

                    if index == 0 {
                        cross_in = cross_in.max(edge_length(track.intro, length));
                    }

                    cross_out = place.overlap;

                    if index + 1 == track.items.len() {
                        cross_out = cross_out.max(edge_length(track.outro, length));
                    }
                }

                for (fade, entering) in
                    [(item.fade_in.unwrap_or(0.0), true), (item.fade_out.unwrap_or(0.0), false), (cross_in, true), (cross_out, false)]
                {
                    let fade = fade.min(length);

                    if fade > 0.0 {
                        filters.push(if entering {
                            format!("afade=t=in:st=0:d={}", num(fade))
                        } else {
                            format!("afade=t=out:st={}:d={}", num(length - fade), num(fade))
                        });
                    }
                }

                if place.start > 0.0 {
                    filters.push(format!("adelay={}:all=1", num(place.start * 1000.0)));
                }

                let out = self.label("a");

                self.audio.push(format!("[{input}:a]{}[{out}]", filters.join(",")));
                labels.push(out);
                self.audible = true;
            }
        }

        let heads: String = labels.iter().map(|label| format!("[{label}]")).collect();

        self.audio.push(if labels.len() == 1 {
            format!("{heads}anull[mix]")
        } else {
            format!("{heads}amix=inputs={}:duration=longest:normalize=0:dropout_transition=0[mix]", labels.len())
        });
    }
}

/// 文字入场或出场动画的时长
fn motion_length(animation: &TextAnimation, length: f64) -> f64 {
    if animation.duration > 0.0 { animation.duration } else { 0.4 }.min(length / 2.0).max(0.05)
}

fn scale_filter(base: Option<String>, scale: &Ex) -> String {
    let factor = match base {
        Some(base) => format!("{base}*{}", scale.text("t")),
        None => scale.text("t"),
    };
    let eval = if scale.is_const() { "" } else { ":eval=frame" };

    format!("scale=w='max(2,round(iw*{factor}))':h='max(2,round(ih*{factor}))'{eval}")
}

/// 叠加位置：画面中心在 `(x, y)`（以成片宽高为 1，中心为原点），`var` 为时间线上的时间变量
fn overlay_position(geo: &Geo, w: u32, h: u32, var: &str) -> String {
    format!("x='{w}/2+({})*{w}-overlay_w/2':y='{h}/2+({})*{h}-overlay_h/2'", geo.x.text(var), geo.y.text(var))
}

/// 不透明度：常量用 `colorchannelmixer`，随时间变化的用 `geq` 逐帧改 alpha
fn opacity_filter(opacity: &Ex) -> String {
    match opacity {
        Ex::Const(value) => format!("colorchannelmixer=aa={}", num(value.clamp(0.0, 1.0))),
        expr => format!("format=gbrap,geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*clip({},0,1)',format=rgba", expr.text("T")),
    }
}

fn alpha_fade(entering: bool, span: f64, length: f64) -> String {
    if entering {
        format!("fade=t=in:st=0:d={}:alpha=1", num(span))
    } else {
        format!("fade=t=out:st={}:d={}:alpha=1", num((length - span).max(0.0)), num(span))
    }
}

/// 变速：`atempo` 每级 0.5 到 2，超出的拆成几级
fn tempo_filters(speed: f64) -> Vec<String> {
    let mut remaining = if speed > 0.0 { speed } else { 1.0 };
    let mut filters = Vec::new();

    while remaining > 2.0 + 1e-9 {
        filters.push("atempo=2".to_owned());
        remaining /= 2.0;
    }

    while remaining < 0.5 - 1e-9 {
        filters.push("atempo=0.5".to_owned());
        remaining /= 0.5;
    }

    if (remaining - 1.0).abs() > 1e-9 {
        filters.push(format!("atempo={}", num(remaining)));
    }

    filters
}

/// 旧客户端的默认文字样式
pub fn default_text_style() -> TextStyle {
    TextStyle {
        font: "sans".into(),
        size: 0.045,
        weight: 700,
        italic: None,
        color: "#ffffff".into(),
        stroke: Some(0.1),
        stroke_color: Some("#000000".into()),
        shadow: Some(true),
        background: None,
        align: "center".into(),
        line_height: 1.25,
        width: 0.86,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use shotpoet_editor::{Item, SourceInfo, TextStyle, Transform, Transition, layout_timeline};

    use super::*;

    fn video(id: &str, duration: f64) -> Source {
        Source {
            path: PathBuf::from(format!("/media/{id}.mp4")),
            info: SourceInfo { kind: SourceKind::Video, src: id.into(), duration, width: 640, height: 360 },
            has_audio: true,
        }
    }

    fn track(key: &str, kind: TrackKind, main: bool, items: Vec<Item>) -> Track {
        Track {
            key: key.into(),
            kind,
            main: main.then_some(true),
            muted: None,
            hidden: None,
            locked: None,
            subtitles: None,
            intro: None,
            outro: None,
            items,
        }
    }

    /// 含转场、变速、画中画与文字的时间线：滤镜图里的节点与参数齐全，转场的偏移与时长和布局一致
    #[test]
    fn filter_graph_matches_layout() {
        let a = Item {
            key: "a".into(),
            upload: Some("a".into()),
            source_in: Some(1.0),
            source_out: Some(5.0),
            transition: Some(shotpoet_editor::Transition { kind: TransitionKind::SlideLeft, duration: 1.0 }),
            ..Default::default()
        };
        let b = Item {
            key: "b".into(),
            media: Some("b".into()),
            source_out: Some(4.0),
            speed: Some(2.0),
            fade_out: Some(0.5),
            ..Default::default()
        };
        let pip = Item {
            key: "pip".into(),
            upload: Some("a".into()),
            start: Some(1.0),
            source_out: Some(2.0),
            transform: Some(Transform { x: 0.25, y: -0.25, scale: 0.3, rotation: 10.0, flip_x: None, flip_y: None }),
            enter: Some(Transition { kind: TransitionKind::Fade, duration: 0.2 }),
            ..Default::default()
        };
        let style = TextStyle {
            font: "sans".into(),
            size: 0.05,
            weight: 700,
            italic: None,
            color: "#ffffff".into(),
            stroke: None,
            stroke_color: None,
            shadow: None,
            background: None,
            align: "center".into(),
            line_height: 1.2,
            width: 0.8,
        };
        let text = Item {
            key: "t".into(),
            start: Some(0.5),
            duration: Some(2.0),
            text: Some("Hello".into()),
            style: Some(style),
            ..Default::default()
        };
        let mut main = track("main", TrackKind::Video, true, vec![a, b]);

        main.intro = Some(Transition { kind: TransitionKind::Black, duration: 0.5 });

        let timeline = Timeline {
            ratio: None,
            tracks: vec![track("t1", TrackKind::Text, false, vec![text]), track("v2", TrackKind::Video, false, vec![pip]), main],
        };
        let sources =
            HashMap::from([("a".to_owned(), video("a", 10.0)), ("pip".to_owned(), video("a", 10.0)), ("b".to_owned(), video("b", 8.0))]);
        let layout = layout_timeline(&timeline, |item| sources.get(&item.key).map(|source| &source.info));
        let dir = tempfile::tempdir().unwrap();
        let params = Params { width: 1280, height: 720, fps: 30 };
        let plan = build(&timeline, &layout, &sources, &params, dir.path()).unwrap();
        let graph = plan.filter_complex(None);

        // a 长 4 秒，b 为 4 秒区间两倍速、长 2 秒；转场取 min(1, 4/2, 2/2) = 1，b 在 3 秒开始
        let b = layout.placements["b"];

        assert_eq!((layout.placements["a"].length, b.start, b.length, layout.placements["a"].overlap), (4.0, 3.0, 2.0, 1.0));
        assert!(
            graph.contains(&format!("xfade=transition=slideleft:duration={}:offset={}", num(layout.placements["a"].overlap), num(b.start))),
            "{graph}"
        );
        assert_eq!(layout.duration, 5.0);

        // 变速、片头淡入、叠加位置与时间线平移、音频摆位与混音
        assert!(graph.contains("setpts=(PTS-STARTPTS)/2"), "{graph}");
        assert!(graph.contains("fade=t=in:st=0:d=0.5:color=black"), "{graph}");
        assert!(graph.contains("atempo=2"), "{graph}");
        assert!(graph.contains("afade=t=out:st=1.5:d=0.5"), "{graph}");
        assert!(graph.contains("adelay=3000:all=1"), "{graph}");
        assert!(graph.contains("amix=inputs=4:duration=longest:normalize=0"), "{graph}");
        assert!(graph.contains("setpts=PTS+1/TB"), "{graph}");
        assert!(graph.contains("rotate=a=0.174533"), "{graph}");
        assert!(graph.contains("fade=t=in:st=0:d=0.2:alpha=1"), "{graph}");
        assert!(graph.contains("overlay=x='1280/2+(0.25)*1280-overlay_w/2':y='720/2+(-0.25)*720-overlay_h/2'"), "{graph}");
        assert!(graph.contains("[vout]") && graph.contains("[aout]"));

        // 文字是一张 PNG 输入，叠加到 0.5 秒起
        let text_inputs: Vec<_> = plan.inputs.iter().filter(|args| args.last().is_some_and(|path| path.ends_with(".png"))).collect();

        assert_eq!(text_inputs.len(), 1, "{:?}", plan.inputs);
        assert!(graph.contains("setpts=PTS+0.5/TB"), "{graph}");

        // 视频输入带入点与区间
        assert!(
            plan.inputs.iter().any(|args| args.starts_with(&["-ss".to_owned(), "1".to_owned(), "-t".to_owned(), "4".to_owned()])),
            "{:?}",
            plan.inputs
        );
    }

    #[test]
    fn tempo_chain() {
        assert_eq!(tempo_filters(1.0), Vec::<String>::new());
        assert_eq!(tempo_filters(2.0), vec!["atempo=2"]);
        assert_eq!(tempo_filters(4.0), vec!["atempo=2", "atempo=2"]);
        assert_eq!(tempo_filters(3.0), vec!["atempo=2", "atempo=1.5"]);
        assert_eq!(tempo_filters(0.25), vec!["atempo=0.5", "atempo=0.5"]);
    }
}
