//! 自选颜色：文字、描边与背景在色板之外的颜色，由饱和度与明度的方块、色相条和十六进制输入框选取

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::panels::parse_color;
use super::widgets::inset_ring;
use super::{EditingStage, Gesture, Menu};
use crate::theme::{Palette, Typography};

pub(super) type ColorCallback = Rc<dyn Fn(&mut EditingStage, Option<String>, &mut Context<EditingStage>)>;

/// 正在选取的颜色：色相、饱和度与明度分开保存，选到灰色时色相不变
#[derive(Clone)]
pub struct ColorPick {
    pub(super) anchor: String,
    hue: f32,
    saturation: f32,
    value: f32,
    on_pick: ColorCallback,
}

impl ColorPick {
    pub(super) fn new(anchor: String, color: &str, on_pick: ColorCallback) -> Self {
        let mut pick = Self { anchor, hue: 0., saturation: 0., value: 1., on_pick };

        pick.set(parse_color(color));
        pick
    }

    fn set(&mut self, color: Rgba) {
        let max = color.r.max(color.g).max(color.b);
        let span = max - color.r.min(color.g).min(color.b);

        self.value = max;
        self.saturation = if max > 0. { span / max } else { 0. };

        if span > 0. {
            self.hue = if max == color.r {
                ((color.g - color.b) / span).rem_euclid(6.)
            } else if max == color.g {
                (color.b - color.r) / span + 2.
            } else {
                (color.r - color.g) / span + 4.
            } / 6.;
        }
    }

    fn color(&self) -> Rgba {
        let channel = |offset: f32| {
            let k = (offset + self.hue * 6.).rem_euclid(6.);

            self.value * (1. - self.saturation * k.min(4. - k).clamp(0., 1.))
        };

        Rgba { r: channel(5.), g: channel(3.), b: channel(1.), a: 1. }
    }

    fn hex(&self) -> String {
        let color = self.color();
        let byte = |value: f32| (value * 255.).round() as u8;

        format!("#{:02x}{:02x}{:02x}", byte(color.r), byte(color.g), byte(color.b))
    }
}

/// 打开取色的按钮：一圈色相
pub(super) fn color_wheel() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            const PARTS: usize = 36;
            let center = bounds.center();
            let radius = bounds.size.width / 2.;
            let at = |part: f32| {
                let angle = part / PARTS as f32 * std::f32::consts::TAU;

                point(center.x + radius * angle.sin(), center.y - radius * angle.cos())
            };

            for part in 0..PARTS {
                let mut path = PathBuilder::fill();

                path.move_to(center);
                path.line_to(at(part as f32));
                path.line_to(at(part as f32 + 1.2));
                path.close();

                if let Ok(path) = path.build() {
                    window.paint_path(path, hsla(part as f32 / PARTS as f32, 1., 0.5, 1.));
                }
            }
        },
    )
    .size_full()
}

impl EditingStage {
    pub(super) fn color_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));

        cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                let typed = input.read(cx).value().trim().trim_start_matches('#').to_ascii_lowercase();

                if typed.len() == 6 && typed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    this.pick_color(|pick| pick.set(parse_color(&typed)), cx);
                }
            }
            InputEvent::PressEnter { .. } if matches!(this.menu, Some(Menu::Color(_))) => {
                this.menu = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();

        input
    }

    /// 输入框不在编辑时显示当前颜色
    pub(super) fn sync_color_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Menu::Color(pick)) = &self.menu else { return };
        let hex = pick.hex();

        self.color_input.update(cx, |input, cx| {
            if !input.focus_handle(cx).is_focused(window) && input.value() != hex.as_str() {
                input.set_value(hex, window, cx);
            }
        });
    }

    fn pick_color(&mut self, change: impl FnOnce(&mut ColorPick), cx: &mut Context<Self>) {
        let Some(Menu::Color(pick)) = &mut self.menu else { return };
        let before = pick.hex();

        change(pick);

        let hex = pick.hex();
        let on_pick = pick.on_pick.clone();

        if hex != before {
            on_pick(self, Some(hex), cx);
        }

        cx.notify();
    }

    fn color_down(&mut self, hue: bool, event: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.gesture = Some(Gesture::Color { hue });
        self.color_move(hue, event.position, cx);
    }

    /// 在方块（`hue` 为假）或色相条上拖动
    pub(super) fn color_move(&mut self, hue: bool, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds_of(if hue { "color-hue" } else { "color-area" }) else { return };
        let x = ((position.x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
        let y = ((position.y - bounds.origin.y) / bounds.size.height).clamp(0., 1.);

        self.pick_color(
            |pick| {
                if hue {
                    pick.hue = x;
                } else {
                    (pick.saturation, pick.value) = (x, 1. - y);
                }
            },
            cx,
        );
    }

    pub(super) fn color_menu(&self, pick: &ColorPick, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pure = |hue: f32| hsla(hue, 1., 0.5, 1.);
        let clear = |color: Hsla| color.opacity(0.);
        let shade = |angle: f32, from: Hsla, to: Hsla| {
            div().absolute().top_0().left_0().size_full().rounded(px(12.)).bg(linear_gradient(
                angle,
                linear_color_stop(from, 0.),
                linear_color_stop(to, 1.),
            ))
        };
        let knob = |x: f32, y: f32, color: Hsla| {
            div()
                .absolute()
                .left(relative(x))
                .top(relative(y))
                .ml(px(-8.))
                .mt(px(-8.))
                .size(px(16.))
                .rounded_full()
                .bg(color)
                .border_2()
                .border_color(white())
                .shadow(p.thumb())
        };
        vec![
            div()
                .id("color-area")
                .relative()
                .h(px(136.))
                .rounded(px(12.))
                .bg(pure(pick.hue))
                .child(shade(90., white(), clear(white())))
                .child(shade(180., clear(black()), black()))
                .child(self.measure("color-area"))
                .child(knob(pick.saturation, 1. - pick.value, pick.color().into()))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, event, _, cx| this.color_down(false, event, cx)))
                .into_any_element(),
            div()
                .id("color-hue")
                .relative()
                .h(px(16.))
                .h_flex()
                .children((0..6).map(|part| {
                    let (from, to) = (part as f32 / 6., (part + 1) as f32 / 6.);
                    let strip = div().flex_1().h_full().bg(linear_gradient(
                        90.,
                        linear_color_stop(pure(from), 0.),
                        linear_color_stop(pure(to), 1.),
                    ));

                    match part {
                        0 => strip.rounded_l_full(),
                        5 => strip.rounded_r_full(),
                        _ => strip,
                    }
                }))
                .child(self.measure("color-hue"))
                .child(knob(pick.hue, 0.5, pure(pick.hue)))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, event, _, cx| this.color_down(true, event, cx)))
                .into_any_element(),
            div()
                .h_flex()
                .h(px(32.))
                .items_center()
                .rounded(px(10.))
                .px_2()
                .bg(p.surface_hover)
                .shadow(vec![inset_ring(p.border)])
                .t_body()
                .text_color(p.primary)
                .child(Input::new(&self.color_input).appearance(false).w_full())
                .into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::ColorPick;

    #[test]
    fn hex_round_trip() {
        for color in ["#ffffff", "#000000", "#ffd60a", "#ff453a", "#30d158", "#0a84ff", "#bf5af2", "#7f7f80"] {
            assert_eq!(ColorPick::new(String::new(), color, Rc::new(|_, _, _| {})).hex(), color);
        }
    }
}
