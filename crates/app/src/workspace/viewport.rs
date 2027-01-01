//! 阶段卡片的视口，平移量相对画布中心，缩放以指针所在位置为锚点

use super::*;

const MIN_SCALE: f32 = 0.15;
const MAX_SCALE: f32 = 3.;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Viewport {
    pub(super) scale: f32,
    pub(super) pan: Point<f32>,
}

impl Default for Viewport {
    fn default() -> Self {
        Self { scale: 1., pan: point(0., 0.) }
    }
}

impl Viewport {
    fn zoom(&mut self, at: Point<Pixels>, frame: Bounds<Pixels>, factor: f32) {
        let scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        if self.scale == scale {
            return;
        }
        let offset = at - frame.center();
        let k = scale / self.scale;
        let anchor = |value: Pixels, pan: f32| f32::from(value) * (1. - k) + pan * k;
        self.pan = point(anchor(offset.x, self.pan.x), anchor(offset.y, self.pan.y));
        self.scale = scale;
    }

    pub(super) fn card(&self, stage: Stage, frame: Size<Pixels>) -> Bounds<Pixels> {
        let width = (f32::from(frame.width) - CARD_MARGIN_X * 2.).clamp(CARD_MIN_WIDTH, stage.width()) * self.scale;
        let height = (f32::from(frame.height) - card_margin_y(stage) * 2.).max(CARD_MIN_HEIGHT) * self.scale;
        let x = (frame.width - px(width)) * 0.5 + px(self.pan.x);
        let y = (frame.height - px(height)) * 0.5 + px(self.pan.y);
        Bounds::new(point(x, y), size(px(width), px(height)))
    }
}

impl WorkspaceView {
    pub(super) fn reset_view(&mut self) {
        self.viewport = Viewport::default();
        self.transition = None;
        if matches!(self.drag, Some(Drag::Pan { .. })) {
            self.drag = None;
        }
    }

    pub(super) fn recenter(&mut self, cx: &mut Context<Self>) {
        if self.viewport != Viewport::default() {
            self.transition_from(false, cx);
            cx.notify();
        }
    }

    pub(super) fn transition_from(&mut self, fullscreen: bool, cx: &mut Context<Self>) {
        let frame = self.frame.get().size;
        let from = if fullscreen { Bounds::new(Point::default(), frame) } else { self.viewport.card(self.stage, frame) };
        self.reset_view();
        self.view_seq += 1;
        let id = self.view_seq;
        self.transition = Some((id, from));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(VIEW_MS + 40)).await;
            let _ = this.update(cx, |this, cx| {
                if this.transition.is_some_and(|(seq, _)| seq == id) {
                    this.transition = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn stage_layer(&self, fullscreen: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let frame = self.frame.get().size;
        let target = if fullscreen { Bounds::new(Point::default(), frame) } else { self.viewport.card(self.stage, frame) };
        let compact = !fullscreen
            && self.transition.is_none()
            && self.viewport.scale < 1.
            && (self.viewport.scale < 0.7 || target.size.width < px(CARD_MIN_WIDTH) || target.size.height < px(352.));
        let card = div().occlude().child(if compact { self.preview(p, cx) } else { self.card() });
        if self.transition.is_none() && self.viewport.scale == 1. {
            if fullscreen {
                return card.size_full().into_any_element();
            }
            return div()
                .absolute()
                .size_full()
                .left(px(self.viewport.pan.x))
                .top(px(self.viewport.pan.y))
                .flex()
                .items_center()
                .justify_center()
                .px(px(CARD_MARGIN_X))
                .py(px(card_margin_y(self.stage)))
                .child(card.w_full().max_w(px(self.stage.width())).min_w(px(CARD_MIN_WIDTH)).h_full().min_h(px(CARD_MIN_HEIGHT)))
                .into_any_element();
        }
        let layer = card.absolute().left(target.origin.x).top(target.origin.y).w(target.size.width).h(target.size.height);
        let Some((seq, from)) = self.transition else { return layer.into_any_element() };
        layer
            .with_animation(
                SharedString::from(format!("workspace-view-{seq}")),
                Animation::new(Duration::from_millis(VIEW_MS)).with_easing(crate::ui::motion::cubic_out),
                move |el, t| {
                    let lerp = |a: Pixels, b: Pixels| a + (b - a) * t;
                    el.left(lerp(from.origin.x, target.origin.x))
                        .top(lerp(from.origin.y, target.origin.y))
                        .w(lerp(from.size.width, target.size.width))
                        .h(lerp(from.size.height, target.size.height))
                },
            )
            .into_any_element()
    }

    pub(super) fn measure_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let frame = self.frame.clone();
        let entity = cx.weak_entity();
        canvas(
            move |bounds, window, _| {
                let old = frame.replace(bounds);
                if old.size != bounds.size && old.size.width > px(0.) {
                    let entity = entity.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            if this.viewport != Viewport::default() || this.transition.is_some() {
                                this.reset_view();
                                cx.notify();
                            }
                        });
                    });
                }
            },
            |_, _, _, _| (),
        )
        .absolute()
        .size_full()
    }

    fn zoom_view(&mut self, position: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        if self.drag.is_some() || Fullscreen::get(cx) {
            return;
        }
        self.transition = None;
        self.viewport.zoom(position, self.frame.get(), factor);
        cx.stop_propagation();
        cx.notify();
    }

    // 只拦截带修饰键的滚轮和捏合，卡片内部的普通滚动仍由卡片处理
    pub(super) fn view_gestures(&self, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .size_full()
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| this.zoom_view(event.position, 1. + event.delta, cx)))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                if event.modifiers.control || event.modifiers.platform {
                    let steps = match event.delta {
                        ScrollDelta::Lines(lines) => lines.y * 0.05,
                        _ => f32::from(event.delta.pixel_delta(window.line_height()).y) * 0.002,
                    };
                    let factor = if cfg!(target_os = "macos") && event.modifiers.control { 10. } else { 1. };
                    this.zoom_view(event.position, (steps * factor).exp2(), cx);
                }
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::start_pan))
    }

    pub(super) fn start_pan(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if Fullscreen::get(cx) || self.drag.is_some() {
            return;
        }
        self.drag = Some(Drag::Pan { button: event.button, start: event.position, origin: self.viewport.pan });
        self.transition = None;
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn scroll_view(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if Fullscreen::get(cx) || self.drag.is_some() || event.modifiers.control || event.modifiers.platform {
            return;
        }
        let delta = event.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.shift && dx == 0. {
            self.viewport.pan.x += dy;
        } else {
            self.viewport.pan.x += dx;
            self.viewport.pan.y += dy;
        }
        self.transition = None;
        cx.stop_propagation();
        cx.notify();
    }
}
