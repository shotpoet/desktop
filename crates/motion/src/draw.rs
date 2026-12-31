//! 将每帧的绘制命令投影到独立像素缓冲区

mod filter;
mod geometry;
mod shadow;
mod style;

use std::{borrow::Cow, rc::Rc};

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use tiny_skia::*;

use crate::{Job, text::Fonts};
use style::Brush;

fn n(values: &[Value], index: usize) -> f32 {
    values.get(index).and_then(Value::as_f64).unwrap_or(0.).clamp(-1e6, 1e6) as f32
}

#[derive(Clone)]
struct State {
    ts: Transform,
    ink: Brush,
    fill: Brush,
    stroke: Stroke,
    dash: Vec<f32>,
    dash_offset: f32,
    mask: Option<Rc<Mask>>,
    alpha: f32,
    blend: BlendMode,
    font: String,
    spacing: String,
    align: String,
    baseline: String,
    smooth: bool,
    shadow: Color,
    offset: (f32, f32),
    blur: f32,
    filters: Rc<[filter::Effect]>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            ts: Transform::identity(),
            ink: Brush::Color(Shader::SolidColor(Color::BLACK)),
            fill: Brush::Color(Shader::SolidColor(Color::BLACK)),
            stroke: Stroke::default(),
            dash: vec![],
            dash_offset: 0.,
            mask: None,
            alpha: 1.,
            blend: BlendMode::SourceOver,
            font: "10px sans-serif".to_owned(),
            spacing: String::new(),
            align: String::new(),
            baseline: String::new(),
            smooth: true,
            shadow: Color::TRANSPARENT,
            offset: (0., 0.),
            blur: 0.,
            filters: Rc::default(),
        }
    }
}

impl State {
    fn clip(&mut self, target: &Pixmap, path: &Path, rule: FillRule) {
        if let Some(mask) = &mut self.mask {
            Rc::make_mut(mask).intersect_path(path, rule, true, Transform::identity());
        } else if let Some(mut mask) = Mask::new(target.width(), target.height()) {
            mask.fill_path(path, rule, true, Transform::identity());
            self.mask = Some(Rc::new(mask));
        }
    }

    fn stroke_style(&self) -> Stroke {
        let mut stroke = self.stroke.clone();
        let (sx, sy) = self.ts.get_scale();
        let scale = ((sx + sy) / 2.).clamp(0.0001, 1024.);
        stroke.width = (stroke.width * scale).min(8192.);
        if !self.dash.is_empty() {
            let lengths = self.dash.iter().map(|v| (v * scale).max(0.05)).collect();
            stroke.dash = StrokeDash::new(lengths, self.dash_offset * scale);
        }
        stroke
    }

    fn shape(&self, target: &mut Pixmap, path: &Path, op: &str, rule: FillRule, images: &[Cow<'_, Pixmap>]) {
        let stroking = op.starts_with("stroke");
        if op == "clearRect" {
            let paint = Paint { blend_mode: BlendMode::Clear, ..Default::default() };
            return target.fill_path(path, &paint, rule, Transform::identity(), self.mask.as_deref());
        }
        let stroke = stroking.then(|| self.stroke_style());
        let padding = stroke.as_ref().map_or(0., |s| s.width * s.miter_limit.max(1.) * 0.5);
        let bounds = path.bounds().outset(padding, padding).unwrap_or(path.bounds());
        let brush = if stroking { &self.ink } else { &self.fill };
        let Some((mut shader, region)) = brush.resolve(images, self, bounds) else { return };
        shader.transform(self.ts);
        shader.apply_opacity(self.alpha);
        let mut paint = Paint { shader, ..Default::default() };
        let draw = |target: &mut Pixmap, paint: &Paint, ts, clip: Option<&Mask>| {
            let mut mask;
            let clip = if let Some(region) = &region {
                if let Some(original) = clip {
                    mask = original.clone();
                    mask.intersect_path(region, FillRule::Winding, true, ts);
                } else {
                    let Some(empty) = Mask::new(target.width(), target.height()) else { return };
                    mask = empty;
                    mask.fill_path(region, FillRule::Winding, true, ts);
                }
                Some(&mask)
            } else {
                clip
            };
            if let Some(stroke) = &stroke {
                target.stroke_path(path, paint, stroke, ts, clip);
            } else {
                target.fill_path(path, paint, rule, ts, clip);
            }
        };
        self.compose(target, bounds, |state, target, offset| {
            if state.has_shadow() {
                state.draw_shadow(target, path.bounds(), stroke.as_ref().map_or(0., |s| s.width), |tmp, ts| draw(tmp, &paint, ts, None));
            }
            paint.blend_mode = state.blend;
            draw(target, &paint, offset, state.mask.as_deref());
        });
    }

    fn text(&self, args: &[Value], fonts: &mut Fonts) -> Option<Path> {
        let text = args.first()?.as_str()?;
        let (width, size, path) = fonts.layout(&self.font, text, &self.spacing, true);
        let sx = match args.get(3).and_then(Value::as_f64) {
            Some(max) if width > 0. => (max as f32 / width).clamp(0., 1.),
            _ => 1.,
        };
        let x = n(args, 1)
            - width
                * sx
                * match self.align.as_str() {
                    "center" => 0.5,
                    "right" | "end" => 1.,
                    _ => 0.,
                };
        let y = n(args, 2)
            + size
                * match self.baseline.as_str() {
                    "middle" => 0.32,
                    "hanging" => 0.64,
                    "top" => 0.83,
                    "bottom" | "ideographic" => -0.17,
                    _ => 0.,
                };
        path?.transform(self.ts.pre_translate(x, y).pre_scale(sx, 1.))
    }

    fn image(&self, target: &mut Pixmap, source: &Pixmap, args: &[Value]) {
        let (w, h) = (source.width() as f32, source.height() as f32);
        let Some(full) = Rect::from_xywh(0., 0., w, h) else { return };
        let (source_rect, dest) = match args.len() {
            3 => (Some(full), Rect::from_xywh(n(args, 1), n(args, 2), w, h)),
            5 => (Some(full), geometry::rectangle(&args[1..])),
            9 => (geometry::rectangle(&args[1..]), geometry::rectangle(&args[5..])),
            _ => return,
        };
        let (Some(src), Some(dst)) = (source_rect, dest) else { return };
        if src.width() <= 0. || src.height() <= 0. || dst.width() <= 0. || dst.height() <= 0. {
            return;
        }
        let ts = self
            .ts
            .pre_translate(dst.x(), dst.y())
            .pre_scale(dst.width() / src.width(), dst.height() / src.height())
            .pre_translate(-src.x(), -src.y());
        if !ts.is_valid() {
            return;
        }
        let Some(bounds) = dst.transform(self.ts) else { return };
        let quality = if self.smooth { FilterQuality::Bilinear } else { FilterQuality::Nearest };
        let draw = |target: &mut Pixmap, offset: Transform, blend_mode, mask| {
            let mut local = self.clone();
            local.mask = mask;
            if full != src
                && let Some(clip) = PathBuilder::from_rect(dst).transform(self.ts.post_concat(offset))
            {
                local.clip(target, &clip, FillRule::Winding);
            }
            let config = PixmapPaint { opacity: self.alpha, blend_mode, quality };
            target.draw_pixmap(0, 0, source.as_ref(), &config, ts.post_concat(offset), local.mask.as_deref());
        };
        self.compose(target, bounds, |state, target, offset| {
            if state.has_shadow() {
                state.draw_shadow(target, bounds, 0., |tmp, ts| draw(tmp, ts, BlendMode::SourceOver, None));
            }
            draw(target, offset, state.blend, state.mask.clone());
        });
    }
}

pub(super) fn frame(job: &Job, images: &[Pixmap], commands: &str, fonts: &mut Fonts) -> Result<Pixmap> {
    let mut target = Pixmap::new(job.width, job.height).context("frame size")?;
    let mut pictures: Vec<_> = images.iter().map(Cow::Borrowed).collect();
    let mut pen = PathBuilder::new();
    let mut stack: Vec<(State, usize)> = Vec::new();
    let mut state = State::default();
    let mut budget = crate::script::MAX_COMMANDS;
    // 逐条解析后立即绘制，不在内存中展开整帧命令
    for line in commands.lines() {
        budget = budget.checked_sub(1).context("too many drawing commands")?;
        let command: Vec<Value> = serde_json::from_str(line)?;
        let Some((name, args)) = command.split_first() else { continue };
        let op = name.as_str().unwrap_or("");
        let arg = args.first().unwrap_or(&Value::Null);
        let rule = if arg == "evenodd" { FillRule::EvenOdd } else { FillRule::Winding };
        match op {
            "save" => {
                ensure!(stack.len() < 1024, "too many saves");
                // 每个不同的裁剪区域各占一份整帧遮罩
                let (last, masks) = stack.last().map_or((None, 0), |(s, n)| (s.mask.as_ref(), *n));
                let added = state.mask.as_ref().is_some_and(|mask| last.is_none_or(|last| !Rc::ptr_eq(last, mask)));
                let masks = masks + usize::from(added);
                ensure!(masks <= 64, "too many clips");
                stack.push((state.clone(), masks));
            }
            "restore" => {
                if let Some((previous, _)) = stack.pop() {
                    state = previous;
                }
            }
            "reset" => {
                target.fill(Color::TRANSPARENT);
                pen = PathBuilder::new();
                state = State::default();
                stack.clear();
            }
            "snapshot" => {
                ensure!(pictures.len() - images.len() < crate::MAX_IMAGES, "too many canvas snapshots");
                pictures.push(Cow::Owned(target.clone()));
            }
            "drawImage" => {
                if arg == "canvas" {
                    let source = target.clone();
                    state.image(&mut target, &source, args);
                } else if let Some(source) = arg.as_u64().and_then(|i| images.get(i as usize)) {
                    state.image(&mut target, source, args);
                }
            }
            "fill" | "stroke" | "clip" | "clearRect" | "fillRect" | "strokeRect" | "fillText" | "strokeText" => {
                let path = match op {
                    "fillText" | "strokeText" => state.text(args, fonts),
                    "clearRect" | "fillRect" | "strokeRect" => {
                        geometry::rectangle(args).and_then(|r| PathBuilder::from_rect(r).transform(state.ts))
                    }
                    _ if let Some(steps) = args.get(1).and_then(Value::as_array) => geometry::path2d(steps, state.ts, &mut budget)?,
                    _ => pen.clone().finish(),
                };
                if let Some(path) = path {
                    if op == "clip" {
                        state.clip(&target, &path, rule);
                    } else {
                        state.shape(&mut target, &path, op, rule, &pictures);
                    }
                } else if op == "clip" {
                    state.mask = Mask::new(job.width, job.height).map(Rc::new);
                }
            }
            _ if state.property(op, arg, args) => geometry::check(state.ts)?,
            _ => geometry::add(&mut pen, state.ts, op, args),
        }
    }
    Ok(target)
}
