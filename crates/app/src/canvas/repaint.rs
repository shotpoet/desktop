//! 原生局部重绘、擦除与扩图。选区和扩图框按原图宽高归一化

mod controls;
mod layer;
mod picture;
mod raster;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;
use serde_json::{Value, json};

use crate::{
    canvas::photo::bar::{Leave, Opened},
    i18n::{t, t_with},
    theme::ThemeExt,
    ui::popup::BoundsCell,
};
pub(super) use controls::{slider, slider_fraction};
use layer::Drag;
pub(super) use picture::{Picture, image_file, inspect, upright};
use raster::{Dot, Preview, Step};
pub(super) use raster::{Prepare, overlay};

const MAX_ASPECT: u32 = 3;
/// 扩图按原图比例向外扩展的倍数
const EXTENDED: f32 = 1.25;
const RESOLUTIONS: [(&str, u32); 3] = [("1K", 1024 * 1024), ("2K", 2048 * 2048), ("4K", 3840 * 2160)];
const QUALITIES: [&str; 3] = ["low", "medium", "high"];

struct Resolution {
    name: &'static str,
    pixels: u32,
    qualities: Vec<(&'static str, i64)>,
}

fn available(quote: &Value) -> impl Iterator<Item = Resolution> + '_ {
    let prices = quote.get("credits").unwrap_or(quote);
    RESOLUTIONS.into_iter().filter_map(move |(name, pixels)| {
        let qualities: Vec<_> = QUALITIES
            .into_iter()
            .filter_map(|quality| {
                let credits = prices[format!("edit:{name}:{quality}")].as_i64()?;
                (credits > 0).then_some((quality, credits))
            })
            .collect();
        (!qualities.is_empty()).then_some(Resolution { name, pixels, qualities })
    })
}

fn dimensions(output: &Value) -> (u32, u32) {
    let dimension = |v: &Value| v.as_f64().unwrap_or_default() as u32;
    (dimension(&output["width"]), dimension(&output["height"]))
}

pub(super) fn can_edit(tool: &str, output: &Value, quote: &Value) -> bool {
    let (w, h) = dimensions(output);
    w.min(h) > 0 && (tool == "outpaint" || w.max(h) <= w.min(h).saturating_mul(MAX_ASPECT)) && available(quote).next().is_some()
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Brush,
    Eraser,
    Rect,
    Lasso,
}

impl Mode {
    fn freehand(self) -> bool {
        matches!(self, Self::Brush | Self::Eraser)
    }

    fn step(self, size: f32, points: &[Dot]) -> Option<Step> {
        let &(x, y) = points.first()?;
        let &(u, v) = points.last()?;
        match self {
            Self::Brush | Self::Eraser => Some(Step::Stroke { add: self == Self::Brush, size: size / 100., points: points.to_vec() }),
            Self::Rect if x != u && y != v => Some(Step::Fill(vec![(x, y), (u, y), (u, v), (x, v)])),
            Self::Lasso if points.len() > 2 => Some(Step::Fill(points.to_vec())),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::canvas) struct Frame {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Frame {
    fn centered(w: f32, h: f32) -> Self {
        Self { x: (1. - w) / 2., y: (1. - h) / 2., w, h }
    }
}

pub(super) struct Submit {
    pub body: Value,
    pub prepare: Prepare,
}

pub(super) struct Repaint {
    tool: String,
    source: String,
    size: (u32, u32),
    prompt: Entity<TextareaState>,
    resolutions: Vec<Resolution>,
    resolution: usize,
    quality: &'static str,
    busy: bool,
    original: Option<bool>,

    mode: Mode,
    brush: f32,
    spot: Option<Dot>,
    steps: Vec<Step>,
    undone: Vec<Step>,
    preview: Option<Preview>,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,

    frame: Frame,
    grid: picture::Grid,
    ratio: &'static str,
    bounds: BoundsCell,
    slider: BoundsCell,
    focus: FocusHandle,
    slider_focus: FocusHandle,
    drag: Option<Drag>,

    /// 切分结果放进一个分镜组
    group: bool,
    /// 扩图时展开描述输入框
    describing: bool,
    /// 比例、精细度、分辨率与更多按钮的位置
    anchors: [BoundsCell; 4],
    menu: Opened,
}

impl EventEmitter<Leave> for Repaint {}

pub(super) struct Retry;
impl EventEmitter<Retry> for Repaint {}
impl EventEmitter<Submit> for Repaint {}
impl EventEmitter<Picture> for Repaint {}

impl Repaint {
    #[cfg(target_os = "macos")]
    pub(super) fn edited(&self) -> bool {
        !self.steps.is_empty()
    }

    pub(super) fn new(tool: &str, output: &Value, quote: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let size = dimensions(output);
        let resolutions: Vec<_> = available(quote).collect();
        let resolution = resolutions
            .iter()
            .position(|r| f64::from(r.pixels) * 1.1 >= f64::from(size.0) * f64::from(size.1))
            .unwrap_or_else(|| resolutions.len().saturating_sub(1));
        let extending = tool == "outpaint";
        let placeholder = t(if extending { "canvas.outpaint.placeholder" } else { "desktop.canvas.photo.redrawPlaceholder" });
        let prompt = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder));
        cx.subscribe_in(&prompt, window, |_, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value();
                if let Some((end, _)) = value.char_indices().nth(2000) {
                    input.update(cx, |state, cx| state.set_value(value[..end].to_owned(), window, cx));
                }
                cx.notify();
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            for image in this.image.take().into_iter().chain(this.stale.drain(..)) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let p = cx.theme();
        let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
        Self {
            tool: tool.to_owned(),
            source: output["file"].as_str().or_else(|| output["image"].as_str()).unwrap_or_default().to_owned(),
            size,
            prompt,
            resolutions,
            resolution,
            quality: "medium",
            busy: false,
            original: None,
            mode: Mode::Brush,
            brush: 10.,
            spot: None,
            steps: vec![],
            undone: vec![],
            preview: matches!(tool, "inpaint" | "erase").then(|| Preview::new(aspect, p.accent, p.on_image)),
            image: None,
            stale: vec![],
            frame: if extending { Frame::centered(EXTENDED, EXTENDED) } else { Frame::centered(1., 1.) },
            grid: picture::Grid::even(2, 2),
            ratio: "original",
            bounds: BoundsCell::default(),
            slider: BoundsCell::default(),
            focus: cx.focus_handle(),
            slider_focus: cx.focus_handle().tab_stop(true),
            drag: None,
            group: false,
            describing: false,
            anchors: Default::default(),
            menu: None,
        }
    }

    /// 释放已替换的蒙版图像
    pub(super) fn sweep(&mut self, window: &mut Window) {
        for old in self.stale.drain(..) {
            let _ = window.drop_image(old);
        }
    }

    /// 裁剪后的像素尺寸
    pub(super) fn cropped(&self) -> (u32, u32) {
        let side = |share: f32, size: u32| (share * size as f32).round().max(1.) as u32;
        (side(self.frame.w, self.size.0), side(self.frame.h, self.size.1))
    }

    pub(super) fn frame(&self) -> (f32, f32, f32, f32) {
        let Frame { x, y, w, h } = self.frame;
        (x, y, w, h)
    }

    pub(super) fn canvas_size(&self) -> (u32, u32) {
        self.size
    }

    pub(super) fn set_picture(&mut self, data: picture::Info) {
        self.size = data.size;
        if !self.grid.edited
            && let Some(grid) = data.grid
        {
            self.grid = grid;
        }
    }

    pub(super) fn skip_uploaded(&mut self, saved: &[usize]) {
        if self.tool == "split" && !saved.is_empty() {
            for index in saved {
                self.grid.skipped |= 1 << index;
            }
            self.grid.edited = true;
        }
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.prompt.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn update_quote(&mut self, quote: &Value, cx: &mut Context<Self>) {
        let name = self.resolutions.get(self.resolution).map(|r| r.name);
        self.resolutions = available(quote).collect();
        self.resolution = self.resolutions.iter().position(|r| Some(r.name) == name).unwrap_or(0);
        cx.notify();
    }

    pub(super) fn set_original(&mut self, original: Option<bool>, cx: &mut Context<Self>) {
        self.original = original;
        if original.is_none() {
            self.spot = None;
            if matches!(self.drag.take(), Some(Drag::Draw(_))) {
                self.render_mask(None);
            }
        }
        cx.notify();
    }

    pub(super) fn reset_busy(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        cx.notify();
    }

    fn aspect(&self) -> f32 {
        self.size.0.max(1) as f32 / self.size.1.max(1) as f32
    }

    fn selected(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| p.selected)
    }

    fn render_mask(&mut self, current: Option<&Step>) {
        if let Some(preview) = &self.preview {
            self.stale.extend(self.image.take());
            self.image = preview.image(current);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = &mut self.preview {
            preview.replay(&self.steps);
            self.render_mask(None);
            cx.notify();
        }
    }

    fn push(&mut self, step: Step, cx: &mut Context<Self>) {
        self.steps.push(step);
        self.undone.clear();
        self.refresh(cx);
    }

    pub(super) fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.busy || self.drag.is_some() {
            return;
        }
        let (from, to) = if redo { (&mut self.undone, &mut self.steps) } else { (&mut self.steps, &mut self.undone) };
        if let Some(step) = from.pop() {
            to.push(step);
            self.refresh(cx);
        }
    }

    fn note(&self) -> Option<String> {
        if self.tool != "outpaint" {
            return (!self.selected()).then(|| t("canvas.mask.hint"));
        }
        if self.frame.w * self.frame.h <= 1.001 {
            return Some(t("canvas.outpaint.hint"));
        }
        let result = self.frame.w / self.frame.h * self.aspect();
        (result.max(result.recip()) > MAX_ASPECT as f32).then(|| t_with("canvas.outpaint.narrow", &[("count", MAX_ASPECT.to_string())]))
    }

    fn price(&self) -> (&'static str, i64) {
        let Some(r) = self.resolutions.get(self.resolution) else {
            return ("", 0);
        };
        [self.quality, "medium"]
            .into_iter()
            .find_map(|q| r.qualities.iter().find(|&&(quality, _)| quality == q))
            .unwrap_or(&r.qualities[0])
            .to_owned()
    }

    /// 还不能提交的原因
    fn problem(&self, cx: &App) -> Option<String> {
        match self.original {
            None => return Some(t("canvas.addTo.loading")),
            Some(false) => return Some(t("canvas.picture.failed")),
            _ => {}
        }
        match self.tool.as_str() {
            "crop" => (self.frame.w >= 1. && self.frame.h >= 1.).then(|| t("desktop.canvas.photo.cropHint")),
            "split" => (self.grid.total() < 2 || self.grid.chosen().is_empty()).then(|| t("desktop.canvas.photo.splitHint")),
            _ => self.note().or_else(|| (self.price().1 == 0).then(|| t("canvasRefine.unavailable"))).or_else(|| {
                (self.tool == "inpaint" && self.prompt.read(cx).value().trim().is_empty()).then(|| t("canvas.mask.placeholder"))
            }),
        }
    }

    fn disabled(&self, cx: &App) -> bool {
        self.busy || self.drag.is_some() || self.source.is_empty() || self.prompt.read(cx).is_composing() || self.problem(cx).is_some()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.disabled(cx) {
            return;
        }
        self.busy = true;
        cx.notify();
        if self.tool == "crop" {
            return cx.emit(Picture::Crop(self.frame));
        }
        if self.tool == "split" {
            let columns = if self.group { self.grid.columns.len() + 1 } else { 0 };
            return cx.emit(Picture::Split(columns, self.grid.chosen()));
        }
        if let Some(edit) = self.submission(cx) {
            cx.emit(edit);
        } else {
            self.reset_busy(cx);
        }
    }

    pub(super) fn submission(&self, cx: &App) -> Option<Submit> {
        if self.prompt.read(cx).is_composing() || self.original != Some(true) {
            return None;
        }
        let r = self.resolutions.get(self.resolution)?;
        let (quality, price) = self.price();
        let body = json!({
            "tool":self.tool,"source":self.source,"prompt":self.prompt.read(cx).value().trim(),
            "resolution":r.name,"quality":quality,"maxUnitCredits":price,
        });
        let prepare =
            Prepare { size: self.size, steps: self.steps.clone(), outpaint: (self.tool == "outpaint").then_some((self.frame, r.pixels)) };
        Some(Submit { body, prepare })
    }
}
