//! 时间线到引擎片段的翻译。轨道自下而上：主轨、主轨的转场、其余轨道（在前的盖住在后的）；每个片段单独占一条轨道，
//! 主轨相邻两段在转场期间重叠

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use concat_core::animate::RidingMask;
use concat_core::mask::{MaskShape, ShapeMask, StackedMask};
use concat_export::{ClipKind, ExportBackdrop, ExportClip, ExportKey, TransitionSpec};
use shotpoet_editor::{
    Item, Mask, Placement, SourceInfo, SourceKind, TextMotion, TextStyle, Timeline, Track, TrackKind, Transition, TransitionKind, curve_of,
    default_text_style, edge_length, key_value, layout_timeline, source_span, speed_of, text_motion, transform_at, transition_pack,
};

use crate::curve::Span;
use crate::error::Result;
use crate::text::{FontBook, render_shown};
use crate::{Engine, analysis, effects, engine};

/// 模糊背景的力度，引擎按画面短边的十二分之一换算成模糊半径
const BACKDROP: f64 = 0.36;
/// 缩放转场结束时放大的比例
const ZOOM: f64 = 0.6;
/// 空文字的占位的不透明度
const EMPTY_OPACITY: f64 = 0.5;
/// 关键帧换算允许的误差：位置与缩放、角度、不透明度与音量
const PLACE: f64 = 1e-4;
const ANGLE: f64 = 0.02;
const LEVEL: f64 = 2e-3;
/// 引擎混合图层所用线性光的伽马
const GAMMA: f64 = 2.4;

/// 一个可读的本地素材：`info` 为类型、时长（秒，图片为 0）与宽高，`has_audio` 为文件带不带声音
#[derive(Clone, Debug)]
pub struct Source {
    pub path: PathBuf,
    pub info: SourceInfo,
    pub has_audio: bool,
}

/// 翻译好的时间线
pub struct Scene {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 总时长（秒）
    pub duration: f64,
    /// 文字片段的图片尺寸（像素），键为片段标识
    pub text_sizes: HashMap<String, (u32, u32)>,
    clips: Vec<ExportClip>,
    texts: Vec<Text>,
    pub(crate) tasks: Vec<analysis::Task>,
}

/// 一个文字片段：播放时的各段，与不带入场和出场动画的完整文字
struct Text {
    key: String,
    moving: Vec<ExportClip>,
    whole: ExportClip,
}

/// 某一刻在画布上的样子：`x`、`y` 为偏离中心的画布宽高比例
#[derive(Clone, Copy)]
struct Pose {
    x: f64,
    y: f64,
    scale: f64,
    rotation: f64,
    opacity: f64,
}

struct Canvas {
    width: f64,
    height: f64,
    fps: f64,
}

/// 片段两端的转场
#[derive(Clone, Copy, Default)]
struct Edges {
    enter: Option<Transition>,
    exit: Option<Transition>,
}

impl Edges {
    fn new(enter: Option<Transition>, exit: Option<Transition>, length: f64) -> Edges {
        let edge = |transition: Option<Transition>| {
            let duration = edge_length(transition, length);

            transition.filter(|_| duration > 0.0).map(|found| Transition { duration, ..found })
        };

        Edges { enter: edge(enter), exit: edge(exit) }
    }

    /// 此刻的转场、进行到的比例与是否入场
    fn at(&self, local: f64, length: f64) -> Option<(TransitionKind, f64, bool)> {
        if let Some(enter) = self.enter.filter(|enter| local < enter.duration) {
            return Some((enter.kind, local / enter.duration, true));
        }

        let exit = self.exit.filter(|exit| local > length - exit.duration)?;

        Some((exit.kind, (local - (length - exit.duration)) / exit.duration, false))
    }

    fn marks(&self, length: f64) -> impl Iterator<Item = f64> {
        self.enter.map(|enter| enter.duration).into_iter().chain(self.exit.map(|exit| length - exit.duration))
    }
}

/// 按形状露出、不改变位置与不透明度的转场
fn shaped(kind: TransitionKind) -> bool {
    matches!(kind, TransitionKind::WipeLeft | TransitionKind::WipeRight | TransitionKind::Circle)
}

/// 叠加画面在入场或出场中的位移、放大与不透明度，另一侧是透明的空白
fn entrance(pose: Pose, (kind, progress, entering): (TransitionKind, f64, bool)) -> Pose {
    let reversed = kind.reversed(entering);
    let second = entering != reversed;
    let p = if reversed { 1.0 - progress } else { progress };
    let slide = if second { 1.0 - p } else { -p };

    match kind {
        TransitionKind::Fade | TransitionKind::Black | TransitionKind::White => {
            Pose { opacity: pose.opacity * if second { p } else { 1.0 - p }, ..pose }
        }
        TransitionKind::SlideLeft => Pose { x: pose.x + slide, ..pose },
        TransitionKind::SlideRight => Pose { x: pose.x - slide, ..pose },
        TransitionKind::SlideUp => Pose { y: pose.y + slide, ..pose },
        TransitionKind::SlideDown => Pose { y: pose.y - slide, ..pose },
        TransitionKind::Zoom => {
            let zoom = 1.0 + ZOOM * p;

            Pose {
                x: pose.x * zoom,
                y: pose.y * zoom,
                scale: pose.scale * zoom,
                opacity: pose.opacity * (1.0 - p * p * (3.0 - 2.0 * p)),
                ..pose
            }
        }
        _ => pose,
    }
}

fn pose_of(item: &Item, local: f64) -> Pose {
    let (transform, opacity) = transform_at(item, local);

    Pose { x: transform.x, y: transform.y, scale: transform.scale, rotation: transform.rotation, opacity }
}

fn keyframe_marks(item: &Item) -> Vec<f64> {
    item.keyframes.iter().flat_map(|all| all.values()).flatten().map(|key| key.t).collect()
}

/// 不变的取值写进片段自身，变化的写成关键帧
fn drive(clip: &mut ExportClip, property: &str, points: Vec<(f64, f64)>) {
    let (field, rest) = match property {
        "scale" => (&mut clip.scale, 1.0),
        "offsetX" => (&mut clip.offset_x, 0.0),
        "offsetY" => (&mut clip.offset_y, 0.0),
        "rotation" => (&mut clip.rotation, 0.0),
        "opacity" => (&mut clip.opacity, 1.0),
        _ => (&mut clip.volume, 1.0),
    };

    if let [(_, only)] = points.as_slice() {
        *field = *only;
        return;
    }

    *field = rest;
    clip.animation.extend(points.into_iter().map(|(at, value)| ExportKey {
        property: property.to_owned(),
        at,
        value,
        ease: [0.0, 0.0, 1.0, 1.0],
    }));
}

/// 画面的位置、缩放与角度；`base` 为适配画布时额外的放大
fn place(clip: &mut ExportClip, span: &Span, base: f64, pose: impl Fn(f64) -> Pose) {
    drive(clip, "scale", span.sample(PLACE, |t| (pose(t).scale * base).max(0.001)));
    drive(clip, "offsetX", span.sample(PLACE, |t| pose(t).x));
    drive(clip, "offsetY", span.sample(PLACE, |t| pose(t).y));
    drive(clip, "rotation", span.sample(ANGLE, |t| pose(t).rotation));
}

/// 片段的声音：音量（关键帧优先）乘以淡入淡出与转场期间的渐强渐弱
fn sound(clip: &mut ExportClip, item: &Item, length: f64, cross: (f64, f64)) {
    let (fade_in, fade_out) = (item.fade_in.unwrap_or(0.0), item.fade_out.unwrap_or(0.0));
    let ramp = |elapsed: f64, seconds: f64| if seconds > 0.0 { (elapsed / seconds).clamp(0.0, 1.0) } else { 1.0 };
    let keys = item.keyframes.as_ref().and_then(|all| all.get("volume")).map(Vec::as_slice);
    let mut marks = keyframe_marks(item);

    marks.extend([fade_in, length - fade_out, cross.0, length - cross.1]);

    let span = Span { from: 0.0, length, marks };
    let points = span.sample(LEVEL, |t| {
        let fade = ramp(t, fade_in).min(ramp(length - t, fade_out));

        (key_value(keys, t, item.volume.unwrap_or(1.0)) * fade * ramp(t, cross.0) * ramp(length - t, cross.1)).max(0.0)
    });

    drive(clip, "volume", points);
}

fn mask(mask: &Mask) -> RidingMask {
    let shape = match mask.shape.as_str() {
        "linear" => MaskShape::Linear,
        "mirror" => MaskShape::Mirror,
        "circle" => MaskShape::Circle,
        "heart" => MaskShape::Heart,
        "star" => MaskShape::Star,
        _ => MaskShape::Rectangle,
    };

    RidingMask::still(StackedMask::adding(ShapeMask {
        shape,
        x: mask.x,
        y: mask.y,
        width: mask.width,
        height: mask.height,
        rotation: mask.rotation,
        roundness: mask.round,
        feather: mask.feather,
        invert: mask.invert,
    }))
}

/// 裁剪为左、上、右、下各去掉的比例
fn crop_of(item: &Item) -> [f64; 4] {
    item.crop.map_or([0.0; 4], |crop| [crop.left, crop.top, crop.right, crop.bottom].map(|side| side.max(0.0)))
}

/// 片段的画面
fn picture(clip: &mut ExportClip, item: &Item, source: &Source, length: f64, main: bool, edges: Edges, canvas: &Canvas) {
    let image = source.info.kind == SourceKind::Image;
    let (from, to) = if image { item.zoom_range() } else { (1.0, 1.0) };
    let mut marks = keyframe_marks(item);

    marks.extend(edges.marks(length));

    let span = Span { from: 0.0, length, marks };
    let pose = |t: f64| {
        let mut pose = pose_of(item, t);

        pose.scale *= from + (to - from) * (t / length.max(1e-6)).clamp(0.0, 1.0);

        match edges.at(t, length).filter(|_| !main) {
            Some(edge) => entrance(pose, edge),
            None => pose,
        }
    };
    let mut crop = crop_of(item);
    let mut base = 1.0;
    // 画面在画布上的宽高比例，缩放为 1 时
    let mut size = (1.0, 1.0);
    let cover = item.fit.as_deref() == Some("cover");

    if source.info.width > 0 && source.info.height > 0 {
        let wide = f64::from(source.info.width) * (1.0 - crop[0] - crop[2]).max(0.01) / canvas.width;
        let tall = f64::from(source.info.height) * (1.0 - crop[1] - crop[3]).max(0.01) / canvas.height;
        let longest = wide.max(tall);

        size = (wide / longest, tall / longest);

        if cover {
            // 画面居中且不缩小时，超出画布的部分不会露出来，直接裁掉
            let centred = [span.sample(PLACE, |t| pose(t).x), span.sample(PLACE, |t| pose(t).y), span.sample(ANGLE, |t| pose(t).rotation)]
                .iter()
                .all(|points| matches!(points.as_slice(), [(_, value)] if value.abs() < 1e-9))
                && span.sample(PLACE, |t| pose(t).scale).iter().all(|(_, scale)| *scale >= 1.0 - 1e-9);
            // 露在画布里的比例
            let shown = (tall / wide).min(1.0).min(wide / tall);

            if centred && shown >= 0.1 {
                let (side, kept) = if wide > tall { (0, 1.0 - crop[0] - crop[2]) } else { (1, 1.0 - crop[1] - crop[3]) };
                let extra = kept * (1.0 - shown) / 2.0;

                crop[side] += extra;
                crop[side + 2] += extra;
                size = (1.0, 1.0);
            } else {
                base = 1.0 / size.0.min(size.1);
            }
        }

        clip.media_width = Some(source.info.width);
        clip.media_height = Some(source.info.height);
    }

    let transform = item.transform.unwrap_or(shotpoet_editor::Transform::IDENTITY);

    clip.flip_h = transform.flip_x == Some(true);
    clip.flip_v = transform.flip_y == Some(true);
    clip.crop = crop.iter().any(|side| *side > 0.0).then_some(crop);
    clip.effects.extend(item.color.as_ref().and_then(effects::grade));

    if let Some(fx) = &item.fx {
        clip.effects.extend(effects::packs(&fx.effects));
        clip.masks.extend(fx.mask.as_ref().map(mask));

        if let Some(blend) = fx.blend.as_ref().filter(|_| !main) {
            clip.blend = blend.clone();
        }
    }

    if main && !cover {
        clip.backdrop = Some(ExportBackdrop::Blur { amount: BACKDROP });
    }

    place(clip, &span, base, pose);

    let opacity = |t: f64| pose(t).opacity.clamp(0.0, 1.0);

    if main {
        // 主轨下面是黑底，按显示编码变暗的比例可以准确换算
        drive(clip, "opacity", span.sample(LEVEL, |t| opacity(t).powf(GAMMA)));
        return;
    }

    let points = span.sample(LEVEL, opacity);

    if !matches!(points.as_slice(), [(_, value)] if *value >= 1.0) {
        clip.effects.push(effects::opacity(points));
    }

    for (edge, entering) in [(edges.enter, true), (edges.exit, false)] {
        let Some(edge) = edge.filter(|edge| shaped(edge.kind)) else { continue };
        let second = entering != edge.kind.reversed(entering);
        // 进出之外的时间画面完整露出，边缘的过渡带在画布外
        let clear = if second { 1.1 } else { -0.1 };
        let (moment, hair) = (edge.duration / length, 1e-6);
        let progress = match (entering, second) {
            (true, _) => vec![(0.0, 0.0), (moment, 1.0), (moment + hair, clear), (1.0, clear)],
            (false, true) => vec![(0.0, clear), (1.0 - moment - hair, clear), (1.0 - moment, 1.0), (1.0, 0.0)],
            (false, false) => vec![(0.0, clear), (1.0 - moment - hair, clear), (1.0 - moment, 0.0), (1.0, 1.0)],
        };

        clip.effects.push(effects::reveal(
            edge.kind,
            second,
            canvas.width / canvas.height,
            vec![
                ("progress", progress),
                ("x", span.sample(PLACE, |t| pose(t).x + 0.5)),
                ("y", span.sample(PLACE, |t| pose(t).y + 0.5)),
                ("w", span.sample(PLACE, |t| pose(t).scale * base * size.0)),
                ("h", span.sample(PLACE, |t| pose(t).scale * base * size.1)),
                ("angle", span.sample(ANGLE, |t| pose(t).rotation)),
            ],
        ));
    }
}

/// 主轨上的转场片段，盖住 `lanes` 以下的全部画面
fn transition(spec: TransitionSpec, start: f64, lane: usize) -> ExportClip {
    let mut clip = ExportClip::blank(ClipKind::Transition, start, spec.duration, lane);

    clip.transition = Some(spec);

    clip
}

/// 引擎在线性光里混合半透明像素，把按显示编码混合的不透明度换算过去；`level` 为像素亮度，背景取中间亮度
fn light_alpha(level: f64, alpha: f64) -> f64 {
    const UNDER: f64 = 0.5;

    if alpha <= 0.0 || alpha >= 1.0 || (level - UNDER).abs() < 0.02 {
        return alpha;
    }

    let mixed = (UNDER + (level - UNDER) * alpha).powf(GAMMA);

    ((mixed - UNDER.powf(GAMMA)) / (level.powf(GAMMA) - UNDER.powf(GAMMA))).clamp(0.0, 1.0)
}

/// 画好的文字图片
#[derive(Clone)]
pub(crate) struct Drawn {
    path: PathBuf,
    size: (u32, u32),
    /// 有内容的像素的平均亮度
    level: f64,
}

impl Engine {
    /// 把文字画成图片，画过的直接使用；没有内容时为 `None`
    fn draw(&self, text: &str, style: &TextStyle, (width, height): (u32, u32), shown: usize) -> Result<Option<Drawn>> {
        let mut hasher = DefaultHasher::new();

        (text, serde_json::to_string(style).unwrap_or_default(), width, height, shown).hash(&mut hasher);

        let key = hasher.finish();
        let path = self.root.join("text").join(format!("{key:016x}.png"));

        if let Some(drawn) = self.drawn.lock().unwrap().get(&key).filter(|drawn| drawn.path.is_file()) {
            return Ok(Some(drawn.clone()));
        }

        let drawn = render_shown(self.fonts.lock().unwrap().get_or_insert_with(FontBook::load), text, style, width, height, shown)?;
        let Some(mut image) = drawn else { return Ok(None) };
        let size = (image.width(), image.height());
        let (mut light, mut weight) = (0.0, 0.0);

        for pixel in image.pixels_mut() {
            let [r, g, b, a] = pixel.0.map(|channel| f64::from(channel) / 255.0);
            let level = 0.2126 * r + 0.7152 * g + 0.0722 * b;

            light += level * a;
            weight += a;
            pixel.0[3] = (light_alpha(level, a) * 255.0).round() as u8;
        }

        let mut bytes = std::io::Cursor::new(Vec::new());

        image.write_to(&mut bytes, image::ImageFormat::Png)?;
        crate::write(&path, bytes.get_ref())?;

        let drawn = Drawn { path, size, level: if weight > 0.0 { light / weight } else { 1.0 } };

        self.drawn.lock().unwrap().insert(key, drawn.clone());

        Ok(Some(drawn))
    }
}

/// 文字片段：打字机入场按显示的字数分成几段，其余只有一段
fn text(item: &Item, place_at: &Placement, canvas: &Canvas, placeholder: &str, lane: usize) -> Result<Option<(Text, (u32, u32))>> {
    let engine = engine()?;
    let style = item.style.clone().unwrap_or_else(default_text_style);
    let content = item.text.as_deref().unwrap_or_default();
    let empty = content.trim().is_empty();
    let content = if empty { placeholder } else { content };
    let frame = (canvas.width as u32, canvas.height as u32);
    let Some(Drawn { path, size, level }) = engine.draw(content, &style, frame, usize::MAX)? else { return Ok(None) };
    let length = place_at.length;
    let total = content.chars().count();
    // 图片按原尺寸显示
    let base = 1.0 / (canvas.width / f64::from(size.0)).min(canvas.height / f64::from(size.1));
    let piece = |path: PathBuf, from: f64, until: f64, moving: bool| {
        let mut clip = ExportClip::blank(ClipKind::Image, place_at.start + from, until - from, lane);
        let transform = item.transform.unwrap_or(shotpoet_editor::Transform::IDENTITY);
        let mut marks = keyframe_marks(item);

        if let Some(animation) = item.animation.as_ref().filter(|_| moving) {
            // 与 `text_motion` 的时长一致，另加弹出动画变化的时刻
            let seconds = (if animation.duration == 0.0 { 0.4 } else { animation.duration }).min(length / 2.0).max(0.05);

            marks.extend([1.0 / 3.0, 0.7, 1.0].iter().flat_map(|share| [seconds * share, length - seconds * share]));
        }

        clip.path = path.to_string_lossy().into_owned();
        clip.media_width = Some(size.0);
        clip.media_height = Some(size.1);
        clip.flip_h = transform.flip_x == Some(true);
        clip.flip_v = transform.flip_y == Some(true);

        let span = Span { from, length: until - from, marks };
        let pose = |t: f64| {
            let pose = pose_of(item, t);
            let motion = if moving { text_motion(item, t, length) } else { TextMotion::DONE };

            Pose {
                y: pose.y + motion.dy,
                scale: pose.scale * motion.scale,
                opacity: pose.opacity * motion.opacity * if empty { EMPTY_OPACITY } else { 1.0 },
                ..pose
            }
        };

        place(&mut clip, &span, base, pose);
        drive(&mut clip, "opacity", span.sample(LEVEL, |t| light_alpha(level, pose(t).opacity.clamp(0.0, 1.0))));

        clip
    };
    // 每个字数从哪一刻开始显示，对齐到帧
    let mut steps: Vec<(f64, usize)> = Vec::new();
    let frames = (length * canvas.fps).ceil() as usize;

    for index in 0..frames {
        let reveal = text_motion(item, index as f64 / canvas.fps, length).reveal;
        let shown = if reveal >= 1.0 { total } else { (total as f64 * reveal) as usize };

        if steps.last().is_none_or(|(_, last)| *last != shown) {
            steps.push((index as f64 / canvas.fps, shown));
        }

        if reveal >= 1.0 {
            break;
        }
    }

    let mut moving = Vec::new();

    for (index, (from, shown)) in steps.iter().enumerate() {
        let until = steps.get(index + 1).map_or(length, |next| next.0);

        if *shown == 0 || until <= *from {
            continue;
        }

        let path = if *shown >= total { Some(path.clone()) } else { engine.draw(content, &style, frame, *shown)?.map(|drawn| drawn.path) };

        moving.extend(path.map(|path| piece(path, *from, until, true)));
    }

    Ok(Some((Text { key: item.key.clone(), moving, whole: piece(path, 0.0, length, false) }, size)))
}

impl Scene {
    /// 翻译时间线：`sources` 的键为片段标识，没有素材的片段跳过；`placeholder` 为空文字显示的占位，为空时不显示
    pub fn new(
        timeline: &Timeline,
        sources: &HashMap<String, Source>,
        (width, height): (u32, u32),
        fps: u32,
        placeholder: &str,
    ) -> Result<Scene> {
        engine()?;

        let layout = layout_timeline(timeline, |item| sources.get(&item.key).map(|source| &source.info));
        let canvas = Canvas { width: f64::from(width), height: f64::from(height), fps: f64::from(fps) };
        let frame = 1.0 / canvas.fps;
        let mut scene = Scene {
            width,
            height,
            fps,
            duration: layout.duration,
            text_sizes: HashMap::new(),
            clips: Vec::new(),
            texts: Vec::new(),
            tasks: Vec::new(),
        };
        // 主轨的转场盖住主轨，画面都在转场之上的轨道另算
        let main_lanes = timeline.tracks.iter().filter(|track| track.is_main()).map(|track| track.items.len()).max().unwrap_or(0);
        let mut lane = main_lanes + 1;

        // 靠前的轨道盖住靠后的
        for track in timeline.tracks.iter().rev().filter(|track| !track.is_main()) {
            for item in &track.items {
                let Some(place_at) = layout.placements.get(&item.key).filter(|place| place.length > 0.0) else { continue };

                if track.kind == TrackKind::Text {
                    if track.hidden != Some(true)
                        && let Some((found, size)) = text(item, place_at, &canvas, placeholder, lane)?
                    {
                        scene.text_sizes.insert(item.key.clone(), size);
                        scene.texts.push(found);
                    }
                } else if let Some(source) = sources.get(&item.key) {
                    let edges = Edges::new(item.enter, item.exit, place_at.length);

                    if let Some(clip) = media(track, item, source, place_at, lane, edges, (0.0, 0.0), &canvas) {
                        scene.add(clip, item, source)?;
                    }
                }

                lane += 1;
            }
        }

        if let Some(track) = timeline.tracks.iter().find(|track| track.is_main()) {
            scene.main_track(track, sources, &layout.placements, main_lanes, &canvas, frame)?;
        }

        // 总时长包括隐藏的片段与没有素材的片段
        scene.clips.push(ExportClip::blank(ClipKind::Layer, 0.0, layout.duration, lane));

        Ok(scene)
    }

    fn main_track(
        &mut self,
        track: &Track,
        sources: &HashMap<String, Source>,
        placements: &HashMap<String, Placement>,
        lanes: usize,
        canvas: &Canvas,
        frame: f64,
    ) -> Result<()> {
        let visible = track.hidden != Some(true);
        let mut transitions = Vec::new();
        let mut before: Option<(f64, Option<usize>)> = None;

        for (index, item) in track.items.iter().enumerate() {
            let Some(place_at) = placements.get(&item.key) else { continue };
            let first = track.intro.filter(|_| index == 0);
            let last = track.outro.filter(|_| index + 1 == track.items.len());
            let edges = Edges::new(first, last, place_at.length);
            let seconds = |edge: Option<Transition>| edge.map_or(0.0, |found| found.duration);
            // 与前一段重叠的时间，与前一段参加的转场的序号
            let (shared, joined) = before.take().unwrap_or((0.0, None));
            let cross = (seconds(edges.enter).max(shared), seconds(edges.exit).max(place_at.overlap));
            let end = place_at.start + place_at.length;
            let mut roles = Vec::new();

            roles.extend(joined.map(|span| (span, true)));

            if visible {
                if let Some(enter) = edges.enter.filter(|enter| enter.duration >= frame) {
                    transitions.push(transition(effects::edge(enter.kind, enter.duration, true), place_at.start, lanes));
                }

                let join = item.transition.filter(|_| place_at.overlap >= frame);

                if let Some(join) = join {
                    roles.push((transitions.len(), false));
                    let spec = transition_pack(item)
                        .and_then(|pack| effects::pack_join(pack, place_at.overlap))
                        .unwrap_or_else(|| effects::join(join.kind, place_at.overlap));

                    transitions.push(transition(spec, end - place_at.overlap, lanes));
                }

                before = Some((place_at.overlap, join.map(|_| transitions.len() - 1)));

                if let Some(exit) = edges.exit.filter(|exit| exit.duration >= frame) {
                    transitions.push(transition(effects::edge(exit.kind, exit.duration, false), end - exit.duration, lanes));
                }
            } else {
                before = Some((place_at.overlap, None));
            }

            let Some(source) = sources.get(&item.key).filter(|_| place_at.length > 0.0) else { continue };

            if let Some(mut clip) = media(track, item, source, place_at, index, edges, cross, canvas) {
                clip.roles = roles;
                self.add(clip, item, source)?;
            }
        }

        self.clips.extend(transitions);

        Ok(())
    }

    /// 加入素材片段，抠像与防抖需要的分析一并记下
    fn add(&mut self, mut clip: ExportClip, item: &Item, source: &Source) -> Result<()> {
        if let Some(fx) = item.fx.as_ref().filter(|_| matches!(clip.kind, ClipKind::Video | ClipKind::Image)) {
            self.tasks.extend(analysis::apply(engine()?, &mut clip, fx, source));
        }

        self.clips.push(clip);

        Ok(())
    }

    /// 要画与要发声的片段；`still` 为不播放动画、完整显示的文字片段
    pub(crate) fn list(&self, still: Option<&str>) -> Vec<ExportClip> {
        let texts = self
            .texts
            .iter()
            .flat_map(|text| if still == Some(text.key.as_str()) { std::slice::from_ref(&text.whole) } else { text.moving.as_slice() });

        self.clips.iter().chain(texts).cloned().collect()
    }

    pub(crate) fn clips(&self) -> impl Iterator<Item = &ExportClip> {
        self.clips.iter()
    }

    /// 有片段发声
    pub fn audible(&self) -> bool {
        self.clips.iter().any(sounds)
    }
}

pub(crate) fn sounds(clip: &ExportClip) -> bool {
    !clip.muted && matches!(clip.kind, ClipKind::Audio | ClipKind::Video) && clip.has_audio == Some(true)
}

/// 视频、图片或声音片段；既没有画面也没有声音时为 `None`
#[allow(clippy::too_many_arguments)]
fn media(
    track: &Track,
    item: &Item,
    source: &Source,
    place_at: &Placement,
    lane: usize,
    edges: Edges,
    cross: (f64, f64),
    canvas: &Canvas,
) -> Option<ExportClip> {
    let kind = source.info.kind;
    let visible = track.kind == TrackKind::Video && track.hidden != Some(true) && kind != SourceKind::Audio;
    let audible = source.has_audio && kind != SourceKind::Image && track.muted != Some(true) && item.muted != Some(true);
    let kind = match (visible, audible) {
        (true, _) if kind == SourceKind::Image => ClipKind::Image,
        (true, _) => ClipKind::Video,
        (false, true) => ClipKind::Audio,
        (false, false) => return None,
    };
    let mut clip = ExportClip::blank(kind, place_at.start, place_at.length, lane);

    clip.path = source.path.to_string_lossy().into_owned();
    clip.has_audio = Some(source.has_audio);
    clip.muted = !audible;
    clip.media_duration = Some(source.info.duration).filter(|duration| *duration > 0.0);

    if source.info.kind != SourceKind::Image {
        clip.source_start = source_span(item, Some(&source.info)).0;
        clip.speed = speed_of(item);

        if let Some(curve) = curve_of(item) {
            clip.speed_curve = curve.points().iter().map(|(at, times)| (*at, times * clip.speed)).collect();
        }
    }

    if audible {
        sound(&mut clip, item, place_at.length, cross);
        clip.filter_chain = item.fx.as_ref().map(|fx| effects::sound_chain(&fx.effects)).unwrap_or_default();
    }

    if visible {
        picture(&mut clip, item, source, place_at.length, track.is_main(), edges, canvas);
    }

    Some(clip)
}
