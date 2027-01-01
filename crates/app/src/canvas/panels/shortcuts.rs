//! 快捷键面板按当前权限、排版模式和可用宽度显示操作

use super::*;
use crate::ui::segmented::segmented;

fn label(name: &str) -> String {
    match name {
        "comment" => t("canvas.comments.add"),
        "cut" => t("canvas.cut.title"),
        _ => t(&format!("canvas.shortcuts.{name}")),
    }
}

fn cap(key: &str, p: Palette) -> Div {
    let mac = cfg!(target_os = "macos");
    let button = div().h_flex().h(px(24.)).min_w(px(26.)).px(px(6.)).items_center().justify_center().gap(px(4.)).flex_none();
    let gesture = match key {
        "drag" | "doubleClickCanvas" | "click" | "dragCanvas" => "cursor",
        "scroll" | "middleDrag" | "rightClick" => "mouse",
        "pinch" | "panWheel" => "trackpad",
        _ => "",
    };
    if !gesture.is_empty() {
        return button
            .rounded(px(6.))
            .t_caption()
            .bg(p.surface_hover)
            .text_color(p.secondary)
            .child(icon(gesture, 14, p.secondary))
            .child(label(if key == "panWheel" { "scroll" } else { key }));
    }
    let name = match key {
        "cmd" => {
            if mac {
                "⌘"
            } else {
                "Ctrl"
            }
        }
        "shift" => {
            if mac {
                "⇧"
            } else {
                "Shift"
            }
        }
        "alt" => {
            if mac {
                "⌥"
            } else {
                "Alt"
            }
        }
        "Enter" if mac => "↩",
        "Delete" if mac => "⌫",
        "Tab" if mac => "⇥",
        _ => key,
    };
    button.rounded(px(6.)).border_1().border_color(p.border).border_b_2().t_small().child(if key == "space" {
        label(key)
    } else {
        name.to_owned()
    })
}

fn section(name: &str, rows: &[(&str, &[&str], bool)], p: Palette) -> Div {
    let mut list = div()
        .v_flex()
        .w_full()
        .flex_none()
        .child(div().h(px(30.)).h_flex().items_center().t_caption_strong().text_color(p.secondary).child(label(name)));
    for &(action, keys, visible) in rows {
        if !visible {
            continue;
        }
        list = list.child(
            div()
                .h_flex()
                .min_h(px(32.))
                .py(px(3.))
                .w_full()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().min_w_0().flex_1().t_small().child(if action.is_empty() { String::new() } else { label(action) }))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .flex_none()
                        .when(action.is_empty(), |d| d.child(div().t_caption().text_color(p.tertiary).child(label("or"))))
                        .children(keys.iter().map(|key| cap(key, p))),
                ),
        );
    }
    list
}

impl Canvas {
    fn draft_shortcut(&self, width: f32, cx: &Context<Self>) -> Div {
        let this = cx.weak_entity();
        let (enter, modifier) = if cfg!(target_os = "macos") { ("↩", "⇧↩ / ⌘↩") } else { ("Enter", "Shift+Enter / Ctrl+Enter") };
        let options = vec![(true, enter.into()), (false, modifier.into())];
        let change = move |value, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.tools.enter_sends = value;
                this.tools.save();
                this.focus.focus(window, cx);
                cx.notify();
            });
        };
        let size = if cfg!(target_os = "macos") { 196. } else { 376. };
        let vertical = width < size + 150.;
        div()
            .flex_none()
            .gap(px(8.))
            .when(vertical, |d| d.v_flex().w_full())
            .when(!vertical, |d| d.h_flex().items_center().justify_between())
            .child(div().t_small().child(label("sendKey")))
            .child(div().w(px(size.min(width - 40.))).child(segmented("draft-send-key", options, &self.tools.enter_sends, cx, change)))
    }

    pub(super) fn shortcut_panel(&self, cx: &Context<Self>) -> AnyElement {
        let Rect { x, y, w, h } = self.flyout_rect(Panel::Help);
        let p = cx.theme();
        let edit = !self.read_only;
        let live = self.realtime();
        let create = || {
            section(
                "create",
                &[
                    ("continue", &["Tab"], true),
                    ("editNode", &["Enter"], true),
                    ("generate", &["cmd", "Enter"], self.owner()),
                    ("copy", &["cmd", "C"], true),
                    ("paste", &["cmd", "V"], true),
                    ("duplicate", &["cmd", "D"], true),
                    ("dragCopy", &["alt", "drag"], !self.auto),
                    ("link", &["cmd", "L"], true),
                    ("disconnect", &["Delete"], true),
                    ("bypass", &["B"], live),
                ],
                p,
            )
        };
        let select = || {
            section(
                "select",
                &[
                    ("marquee", &["dragCanvas"], true),
                    ("addToSelection", &["shift", "click"], true),
                    ("selectAll", &["cmd", "A"], true),
                    ("find", &["cmd", "F"], true),
                    ("moveAlongTree", &["←", "↑", "→", "↓"], self.auto),
                    ("deselect", &["Esc"], true),
                    ("delete", &["Delete"], edit),
                ],
                p,
            )
        };
        let groups = || {
            section(
                "groups",
                &[("frame", &["shift", "F"], live), ("group", &["cmd", "G"], true), ("ungroup", &["cmd", "shift", "G"], true)],
                p,
            )
        };
        let canvas = || {
            section(
                "canvas",
                &[
                    ("selectTool", &["V"], true),
                    ("handTool", &["H"], true),
                    ("comment", &["C"], edit && live),
                    ("pan", &["space", "drag"], true),
                    ("", &["middleDrag"], true),
                    ("panWheel", &["panWheel"], true),
                    ("zoom", &["cmd", "scroll"], true),
                    ("", &["pinch"], true),
                    ("fitAll", &["cmd", "0"], true),
                    ("fitTree", &["F"], true),
                    ("actualSize", &["cmd", "1"], true),
                    ("minimap", &["M"], self.size.0 >= 768.),
                ],
                p,
            )
        };
        let general = || {
            section(
                "general",
                &[
                    ("undo", &["cmd", "Z"], edit),
                    ("redo", &["cmd", "shift", "Z"], edit),
                    ("contextMenu", &["rightClick"], true),
                    ("", &["doubleClickCanvas"], edit),
                    ("thisPanel", &["?"], true),
                ],
                p,
            )
        };
        let mut columns = if w >= 830. && edit {
            vec![vec![create(), general()], vec![select(), groups()], vec![canvas()]]
        } else if edit {
            vec![vec![create(), select(), groups()], vec![canvas(), general()]]
        } else {
            vec![vec![select(), general()], vec![canvas()]]
        };
        if self.owner() {
            columns.last_mut().unwrap().push(section(
                "cut",
                &[
                    ("play", &["space"], true),
                    ("split", &["S"], true),
                    ("frameStep", &["←", "→"], true),
                    ("secondStep", &["shift", "←", "→"], true),
                    ("ends", &["Home", "End"], true),
                ],
                p,
            ));
        }
        if w < 546. {
            columns = vec![columns.into_iter().flatten().collect()];
        }
        let close = tool("board-help-close", "close", "canvas.shortcuts.close", false, p)
            .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Help, window, cx)));
        let inline = w >= if cfg!(target_os = "macos") { 610. } else { 810. };
        div()
            .id("board-help-panel")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .max_h(px(h))
            .v_flex()
            .p(px(18.))
            .gap(px(10.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .occlude()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_none()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().t_heading().child(label("title")))
                    .when(self.owner() && inline, |d| d.child(self.draft_shortcut(w, cx)))
                    .child(close),
            )
            .child(
                div()
                    .id("board-help-sections")
                    .min_h_0()
                    .v_flex()
                    .overflow_y_scroll()
                    .gap(px(8.))
                    .when(self.owner() && !inline, |d| d.child(self.draft_shortcut(w, cx)))
                    .child(div().h_flex().w_full().flex_none().items_stretch().gap(px(20.)).children(columns.into_iter().enumerate().map(
                        |(idx, col)| {
                            div()
                                .v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(10.))
                                .when(idx > 0, |d| d.pl(px(20.)).border_l_1().border_color(p.border))
                                .children(col)
                        },
                    ))),
            )
            .into_any_element()
    }
}
