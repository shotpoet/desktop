//! 滑块：轨道同分段控件（高 40、圆角 12），填充段 `surface` 最小宽 28，右端是 12 宽的把手，当前值显示在填充段左侧；
//! 把手左侧放不下数值时数值移到把手右侧；点击或拖动轨道改变数值，数值变化时发出 `SliderEvent::Change`

use std::rc::Rc;

use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};
use crate::ui::popup::BoundsCell;

pub enum SliderEvent {
    Change(f64),
}

impl EventEmitter<SliderEvent> for Slider {}

pub struct Slider {
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    format: Rc<dyn Fn(f64) -> String>,
    bounds: BoundsCell,
}

impl Slider {
    pub fn new(value: f64, min: f64, max: f64, step: f64, format: impl Fn(f64) -> String + 'static) -> Self {
        Self { value, min, max, step, format: Rc::new(format), bounds: BoundsCell::default() }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn set_value(&mut self, value: f64, cx: &mut Context<Self>) {
        self.value = value;
        cx.notify();
    }

    fn pick(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.bounds.get();
        let travel = f32::from(bounds.size.width) - 32.;
        if travel <= 0. {
            return;
        }

        let progress = ((f32::from(x - bounds.origin.x) - 24.) / travel).clamp(0., 1.) as f64;
        let raw = self.min + (self.max - self.min) * progress;
        let value = (self.min + ((raw - self.min) / self.step).round() * self.step).clamp(self.min, self.max);

        if (value - self.value).abs() > f64::EPSILON {
            self.value = value;
            cx.emit(SliderEvent::Change(value));
            cx.notify();
        }
    }
}

impl Render for Slider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let target = ((self.value - self.min) / (self.max - self.min)).clamp(0., 1.) as f32;
        let progress = crate::ui::motion::tween(window, &format!("slider-{:?}", cx.entity_id()), target, 150, crate::ui::motion::ease_out);
        let width = f32::from(self.bounds.get().size.width).max(100.);
        let travel = width - 32.;
        let thumb_left = 18. + travel * progress;
        let text = (self.format)(self.value);
        // 数值文字按每字约 8 像素估算宽度
        let text_width = text.chars().count() as f32 * 8.;
        let outside = 8. + text_width + 4. > thumb_left;

        div()
            .id("slider")
            .relative()
            .w_full()
            .h(px(40.))
            .p(px(2.))
            .rounded(px(12.))
            .bg(p.surface_hover)
            .cursor(CursorStyle::ResizeLeftRight)
            .child(self.bounds.track())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| this.pick(event.position.x, cx)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.pick(event.position.x, cx);
                }
            }))
            .child(div().h(px(36.)).w(px(width - 4. - (width - 4. - 28.) * (1. - progress))).rounded(px(10.)).bg(p.surface))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(thumb_left))
                    .w(px(12.))
                    .h(px(36.))
                    .rounded_full()
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .shadow(p.thumb()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(if outside { thumb_left + 12. + 8. } else { 8. }))
                    .t_body()
                    .text_color(p.primary)
                    .whitespace_nowrap()
                    .child(text),
            )
    }
}
