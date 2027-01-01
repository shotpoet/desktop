//! 悬停与按下的底色：160ms 渐变，圆角沿用元素自身，须在设好圆角之后、加入子元素之前调用

use std::{cell::Cell, rc::Rc};

use gpui_kit::*;

use crate::ui::motion::{Track, ease_out};

/// 悬停渐变的时长，按下的时长为一半
const WASH_MS: u64 = 160;

struct State {
    shown: Track,
    held: Track,
    down: Rc<Cell<bool>>,
}

pub trait Wash: Sized {
    /// 悬停时底色渐变到 `hover`
    fn wash(self, hover: impl Into<Hsla>) -> Self {
        let hover = hover.into();

        self.wash_press(hover, hover)
    }

    /// 悬停时底色渐变到 `hover`，按住时为 `press`
    fn wash_press(self, hover: impl Into<Hsla>, press: impl Into<Hsla>) -> Self;
}

impl Wash for Stateful<Div> {
    fn wash_press(mut self, hover: impl Into<Hsla>, press: impl Into<Hsla>) -> Self {
        let radii = self.style().corner_radii.clone();
        let (hover, press) = (hover.into(), press.into());

        self.child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, _| {
                    let over = hitbox.is_hovered(window);
                    let (shown, held, down) = window.with_global_id("wash".into(), |id, window| {
                        window.with_element_state(id, |state: Option<State>, window| {
                            let mut state =
                                state.unwrap_or_else(|| State { shown: Track::settled(0.), held: Track::settled(0.), down: Rc::default() });
                            let target = |on: bool| if on { 1. } else { 0. };
                            let (shown, showing) = state.shown.step(target(over), WASH_MS, ease_out);
                            let (held, holding) = state.held.step(target(over && state.down.get()), WASH_MS / 2, ease_out);

                            if showing || holding {
                                window.request_animation_frame();
                            }

                            ((shown, held, state.down.clone()), state)
                        })
                    });

                    if shown > 0. {
                        let rem = window.rem_size();
                        let corner = |radius: Option<AbsoluteLength>| radius.map_or(px(0.), |radius| radius.to_pixels(rem));
                        let radii = Corners {
                            top_left: corner(radii.top_left),
                            top_right: corner(radii.top_right),
                            bottom_right: corner(radii.bottom_right),
                            bottom_left: corner(radii.bottom_left),
                        }
                        .clamp_radii_for_quad_size(bounds.size);

                        window.paint_quad(fill(bounds, hover.opacity(shown)).corner_radii(radii));

                        if held > 0. {
                            window.paint_quad(fill(bounds, press.opacity(held * shown)).corner_radii(radii));
                        }
                    }

                    let view = window.current_view();
                    let target = hitbox.clone();

                    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && target.is_hovered(window) != over {
                            cx.notify(view);
                        }
                    });

                    if press == hover {
                        return;
                    }

                    let up = down.clone();

                    window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                            down.set(true);
                            cx.notify(view);
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && up.replace(false) {
                            cx.notify(view);
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}
