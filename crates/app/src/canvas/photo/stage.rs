//! 图片编辑的舞台：镜头推近到节点，其他内容压淡，工具条在卡片上方与下方

use super::*;
use crate::canvas::surface::node_icon;

/// 卡面比图片四周各宽 4
pub(super) const INSET: f32 = 4.;
/// 标题行连同与卡面的间距
const TITLE: f32 = 32.;
/// 卡片与上下工具条的间距
const SPACE: f32 = 12.;
const MARGIN: f32 = 24.;
const OPEN: Duration = Duration::from_millis(520);
/// 其他内容压淡的程度
const VEIL: f32 = 0.78;

/// 打开编辑的进度，0 为画布原来的视角，1 为编辑视角
pub(super) fn opening(since: Option<Instant>, window: &mut Window, cx: &App) -> f32 {
    let progress: f32 = since.map_or(1., |at| at.elapsed().as_secs_f32() / OPEN.as_secs_f32());
    if progress >= 1. || cx.reduce_motion() {
        return 1.;
    }
    window.request_animation_frame();
    1. - (1. - progress).powi(4)
}

/// 镜头从 `from` 推到 `to`，缩放按倍数插值
fn approach(from: (XY, f32), to: (XY, f32), progress: f32) -> (XY, f32) {
    let ratio = to.1 / from.1;
    let scale = from.1 * ratio.powf(progress);
    let amount = if (ratio - 1.).abs() > 0.001 { (scale - from.1) / (to.1 - from.1) } else { progress };
    let blend = |a: f32, b: f32| a + (b - a) * amount;
    ((blend(from.0.0, to.0.0), blend(from.0.1, to.0.1)), scale)
}

/// 盖在其他内容上的底色
pub(super) fn veil(progress: f32, p: Palette) -> Hsla {
    Hsla::from(p.board()).opacity(VEIL * progress)
}

/// 卡片的标题行：图标、名称与尺寸
pub(super) fn title_row(glyph: &str, name: String, size: Option<String>, left: f32, top: f32, width: f32, p: Palette) -> Div {
    div()
        .absolute()
        .left(px(left + 2.))
        .top(px(top - TITLE))
        .w(px((width - 4.).max(0.)))
        .h(px(24.))
        .h_flex()
        .items_center()
        .gap(px(8.))
        .text_color(p.accent)
        .child(icon(glyph, 20, p.accent))
        .child(div().flex_1().min_w_0().truncate().t_body_strong().child(name))
        .children(size.map(|size| div().flex_none().t_caption().text_color(p.secondary).child(size)))
}

/// 选中状态的卡面
pub(super) fn sheet(left: f32, top: f32, width: f32, height: f32, p: Palette) -> Div {
    div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(width))
        .h(px(height))
        .rounded(px(16.))
        .bg(p.surface)
        .border_2()
        .border_color(p.accent)
        .shadow(p.node())
}

/// 水平居中于 `center` 的工具条，随打开进度淡入并移到位
pub(super) fn dock(content: AnyElement, center: f32, top: f32, rise: f32, progress: f32, width: f32) -> Div {
    let limit = (width / 2. - 340.).max(0.);
    div()
        .absolute()
        .left(px((center - width / 2.).clamp(-limit, limit)))
        .top(px(top + rise * (1. - progress)))
        .w_full()
        .flex()
        .justify_center()
        .opacity(progress)
        .child(content)
}

/// 推近后的画面：场景、镜头与打开进度
pub(super) struct Scene {
    pub(super) layer: AnyElement,
    camera: (XY, f32),
    pub(super) progress: f32,
}

impl Scene {
    /// 画布坐标换算到窗口坐标
    pub(super) fn place(&self, x: f32, y: f32) -> XY {
        let ((cx, cy), zoom) = self.camera;
        (cx + x * zoom, cy + y * zoom)
    }

    pub(super) fn zoom(&self) -> f32 {
        self.camera.1
    }
}

impl Canvas {
    /// 把 `rect` 推到窗口中左上角为 `at`、宽度为 `width` 的位置
    pub(super) fn photo_scene(&mut self, rect: Rect, at: XY, width: f32, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Scene {
        let origin = self.bounds.get().origin;
        let origin = (f32::from(origin.x), f32::from(origin.y));
        let zoom = width / rect.w;
        let view = ((at.0 - rect.x * zoom, at.1 - rect.y * zoom), zoom);
        let start = ((self.camera.0 + origin.0, self.camera.1 + origin.1), self.scale);
        let progress = opening(self.studio.opened, window, cx);
        let camera = if progress < 1. { approach(start, view, progress) } else { view };
        self.studio.view = Some(((camera.0.0 - origin.0, camera.0.1 - origin.1), camera.1));
        let original = (self.camera, self.scale, self.size);
        let viewport = window.viewport_size();
        (self.camera, self.scale) = camera;
        self.size = (viewport.width.into(), viewport.height.into());
        let layer = self.surface(p, window, cx).into_any_element();
        (self.camera, self.scale, self.size) = original;
        Scene { layer, camera, progress }
    }

    fn photo_zoom_bar(&self, fit: f32, scale: f32, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let step = |id: &'static str, glyph: &'static str, label: &str, factor: f32| {
            bar::glyph(id, glyph, t(label), false, true, p)
                .on_click(cx.listener(move |this, _, _, cx| this.photo_zoom(factor, (0., 0.), (0., 0.), cx)))
        };
        bar::bar("photo-zoom", p)
            .absolute()
            .left(px(16.))
            .bottom(px(16.))
            .child(bar::glyph("photo-fit", "fit", t("canvas.hud.fitAll"), false, true, p).on_click(cx.listener(|this, _, _, cx| {
                this.studio.reset();
                cx.notify();
            })))
            .child(bar::rule(p))
            .child(step("photo-minus", "minus", "canvas.hud.zoomOut", 1. / 1.2))
            .child(
                div()
                    .id("photo-actual")
                    .w(px(48.))
                    .flex_none()
                    .text_center()
                    .t_body()
                    .cursor_pointer()
                    .child(format!("{:.0}%", scale * 100.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.studio.zoom = 1. / fit;
                        this.studio.pan = (0., 0.);
                        cx.notify();
                    })),
            )
            .child(step("photo-plus", "plus", "canvas.hud.zoomIn", 1.2))
    }

    pub(in crate::canvas) fn photo_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.studio.active() || self.viewer.is_some() {
            self.studio.last_focus = window.focused(cx);
        } else if self.studio.last_focus.take().is_some_and(|last| last.is_focused(window))
            && !self.focus.is_focused(window)
            && ui::dialog::current(cx).is_none()
        {
            self.focus.focus(window, cx);
        }
        if self.studio.review.is_some() {
            return self.refinement_view(window, cx);
        }
        let target = self.studio.active.clone()?;
        let editor = self.studio.editor()?;
        let out = self.photo_output(&target)?;
        let (mut w, mut h) = (num(&out["width"]).max(1.), num(&out["height"]).max(1.));
        let p = cx.theme();
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        // 四元组为编辑区域相对图片的位置与尺寸，扩图时大于图片
        let mut frame = (0., 0., 1., 1.);
        let mut widest = width - 160.;
        let mut shown = None;
        let (head, foot) = match &editor {
            Editor::Marks(editor) => {
                let state = editor.read(cx);
                (w, h) = state.size;
                (bar::BAR, state.height())
            }
            Editor::Paint(paint) => {
                let state = paint.read(cx);
                if target.tool == "outpaint" {
                    frame = state.frame();
                }
                if matches!(target.tool, "crop" | "split") {
                    let size = state.canvas_size();
                    (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
                }
                if target.tool == "crop" {
                    shown = Some(state.cropped());
                }
                (state.head(), state.height())
            }
            Editor::Camera(camera) => {
                widest = widest.min(560.);
                (0., camera.read(cx).height())
            }
            Editor::Note(_) => (bar::BAR, 0.),
        };
        let above = MARGIN + TITLE + if head > 0. { head + SPACE } else { 0. };
        let below = MARGIN + if foot > 0. { foot + SPACE } else { 0. };
        let limits = (widest.max(160.), (height - above - below).max(120.));
        let center = (width / 2., above + limits.1 / 2.);
        let room = if target.tool == "outpaint" { 1.5 } else { 1. };
        let fit = (limits.0 / w / frame.2.max(room)).min(limits.1 / h / frame.3.max(room));
        let scale = fit * self.studio.zoom;
        let (iw, ih) = (w * scale, h * scale);
        let x = center.0 - iw * (frame.0 + frame.2 / 2.) + self.studio.pan.0;
        let y = center.1 - ih * (frame.1 + frame.3 / 2.) + self.studio.pan.1;

        let rect = *self.boxes.get(&target.node)?;
        let scene = self.photo_scene(rect, (x, y), iw, p, window, cx);
        let progress = scene.progress;
        let (x, y) = scene.place(rect.x, rect.y);
        let iw = rect.w * scene.zoom();
        let ih = iw * h / w;

        let enhance = matches!(editor, Editor::Marks(_)).then(|| self.enhance_buttons(p, cx)).flatten();
        let (layer, top, bottom) = match editor {
            Editor::Marks(editor) => editor.update(cx, |s, cx| (Some(s.overlay(cx)), s.top(cx), Some(s.bottom(enhance, window, cx)))),
            Editor::Paint(paint) => paint.update(cx, |s, cx| {
                s.sweep(window);
                (Some(s.layer(cx)), s.top(window, cx), s.bottom(window, cx))
            }),
            Editor::Camera(camera) => (None, None, Some(camera.into_any_element())),
            Editor::Note(note) => note.update(cx, |s, cx| (Some(s.layer(cx)), Some(s.top(window, cx)), None)),
        };
        let extending = target.tool == "outpaint";
        let margin = if extending { 0. } else { INSET };
        let card = Rect {
            x: x + iw * frame.0 - margin,
            y: y + ih * frame.1 - margin,
            w: iw * frame.2 + margin * 2.,
            h: ih * frame.3 + margin * 2.,
        };
        let node = self.node(&target.node)?;
        let size = shown.unwrap_or((w as u32, h as u32));
        let title = title_row(node_icon(node), edit::title(node), Some(format!("{} × {}", size.0, size.1)), card.x, card.y, card.w, p);
        let photo = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(iw))
            .h(px(ih))
            .children(
                self.studio
                    .image
                    .clone()
                    .map(|image| img(image).size_full().when(!extending, |d| d.rounded(px(12.))).object_fit(ObjectFit::Fill)),
            )
            .when(!self.space && progress >= 1., |d| d.children(layer));
        let blocked = self.studio.saving || !self.reshoot_pending.is_empty();
        let canvas = div()
            .id("photo-surface")
            .absolute()
            .inset_0()
            .occlude()
            .bg(veil(progress, p))
            .when(self.space, |d| d.cursor(CursorStyle::OpenHand))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.studio.drag = Some(((e.position.x.into(), e.position.y.into()), this.studio.pan));
                }),
            )
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
                let delta = e.delta.pixel_delta(window.line_height());
                if e.modifiers.control || e.modifiers.platform || matches!(e.delta, ScrollDelta::Lines(_)) {
                    this.photo_zoom((f32::from(delta.y) * 0.006).exp(), (e.position.x.into(), e.position.y.into()), center, cx);
                } else {
                    this.studio.pan.0 += f32::from(delta.x);
                    this.studio.pan.1 += f32::from(delta.y);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(move |this, e: &PinchEvent, _, cx| {
                this.photo_zoom(1. + e.delta, (e.position.x.into(), e.position.y.into()), center, cx)
            }))
            .child(title)
            .child(
                sheet(card.x, card.y, card.w, card.h, p)
                    .when(extending, |d| d.p(px(INSET - 2.)).child(div().size_full().rounded(px(8.)).bg(p.surface_hover))),
            )
            .child(photo);
        let middle = card.x + card.w / 2.;
        let top = top.map(|content| {
            let y = (card.y - TITLE - SPACE - head).clamp(12., (height - foot - head - SPACE * 3.).max(12.));
            dock(content, middle, y, -12., progress, width)
        });
        let bottom = bottom.map(|content| {
            let y = (card.y + card.h + SPACE).clamp(12., (height - foot - SPACE).max(12.));
            dock(content, middle, y, 16., progress, width)
        });
        Some(
            div()
                .id("photo-studio")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .occlude()
                .opacity((progress * 3.).min(1.))
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if let Some((start, origin)) = this.studio.drag {
                        this.studio.pan = (origin.0 + f32::from(e.position.x) - start.0, origin.1 + f32::from(e.position.y) - start.1);
                        cx.notify();
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.studio.drag = None))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.studio.drag = None))
                .child(scene.layer)
                .child(canvas)
                .children(top)
                .children(bottom)
                .child(self.photo_zoom_bar(fit, scale, p, cx).opacity(progress))
                .when(blocked, |d| d.child(div().absolute().inset_0().occlude().cursor(CursorStyle::Arrow)))
                .into_any_element(),
        )
    }
}
