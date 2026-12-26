//! 评论标记与讨论。附着节点时使用节点内的比例，平移和缩放只改变标记的位置

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use shotpoet_core::api::canvas_live::{Comment, Discussion, Spot};

use super::*;
use crate::i18n::t_with;
use crate::ui::toast;

#[derive(Default)]
pub(super) struct Comments {
    pub(super) active: bool,
    pub(super) thread: Option<Thread>,
    items: Vec<Comment>,
    revision: u64,
    saving: bool,
}

pub(super) struct Thread {
    spot: Spot,
    parent: Option<String>,
    editing: Option<String>,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
}

impl Canvas {
    pub(in crate::canvas) fn toggle_comments(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.panel = None;
        self.room.comments.active = !self.room.comments.active;
        self.room.comments.thread = None;
        if self.room.comments.active {
            self.reload_comments(cx);
        }
        cx.notify();
    }

    pub(super) fn reload_comments(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(connection) = self.room.connection.clone() else { return };
        self.room.comments.revision += 1;
        let revision = self.room.comments.revision;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { connection.comments().await }).await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.room.comments;
                if state.revision != revision || this.read_only {
                    return;
                }
                let Ok(Ok(items)) = result else {
                    if state.active || state.thread.is_some() {
                        toast::error(cx, t("canvas.comments.failed"));
                    }
                    return;
                };
                if let Some(thread) = &state.thread
                    && let Some(key) = &thread.parent
                {
                    if items.iter().any(|item| item.key == *key) {
                        thread.scroll.scroll_to_bottom();
                    } else {
                        state.thread = None;
                    }
                }
                state.items = items;
                cx.notify();
            });
        })
        .detach();
    }

    fn spot_at(&self, position: Point<Pixels>) -> Spot {
        let (x, y) = self.local(position);
        let (x, y) = self.world(x, y);
        for node in self.nodes.iter().rev() {
            let Some(key) = node["key"].as_str() else { continue };
            if let Some((left, top, w, h)) = self.node_box(key)
                && w > 0.
                && h > 0.
                && (left..=left + w).contains(&x)
                && (top..=top + h).contains(&y)
            {
                return Spot { node: key.to_owned(), x: (x - left) / w, y: (y - top) / h };
            }
        }
        Spot { node: String::new(), x: x.round(), y: y.round() }
    }

    fn comment_position(&self, spot: &Spot) -> Option<(f32, f32)> {
        if spot.node.is_empty() {
            return Some(self.screen(spot.x, spot.y));
        }
        let (x, y, w, h) = self.node_box(&spot.node)?;
        Some(self.screen(x + spot.x * w, y + spot.y * h))
    }

    fn open_thread(&mut self, spot: Spot, parent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.room.comments.saving {
            return;
        }
        let placeholder = t(if parent.is_some() { "canvas.comments.reply" } else { "canvas.comments.placeholder" });
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).submit_on_enter(true).placeholder(placeholder));
        input.update(cx, |editor, cx| editor.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.submit_comment(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        self.room.comments.thread = Some(Thread { spot, parent, editing: None, input, scroll });
        cx.notify();
    }

    fn submit_comment(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(thread) = &self.room.comments.thread else { return };
        let editor = thread.input.read(cx);
        let text = editor.value().trim().to_owned();
        if text.is_empty() || text.chars().count() > 2000 || editor.is_composing() {
            return;
        }
        let change = if let Some(key) = &thread.editing {
            Discussion::Edit(key.clone(), text)
        } else if let Some(key) = &thread.parent {
            Discussion::Reply(key.clone(), text)
        } else {
            Discussion::Post(thread.spot.clone(), text)
        };
        self.change_comment(change, window, cx);
    }

    fn change_comment(&mut self, change: Discussion, window: &Window, cx: &mut Context<Self>) {
        let Some(connection) = self.room.connection.clone() else { return };
        let state = &mut self.room.comments;
        if self.read_only || state.saving {
            return;
        }
        let close = match &change {
            Discussion::Post(_, _) | Discussion::Resolve(_, true) => true,
            Discussion::Delete(key) => state.thread.as_ref().and_then(|it| it.parent.as_ref()) == Some(key),
            _ => false,
        };
        let clear = matches!(change, Discussion::Edit(..) | Discussion::Reply(..));
        state.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = shotpoet_core::spawn(async move { connection.discuss(change).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.room.comments;
                state.saving = false;
                if let Ok(Ok(())) = result {
                    if close {
                        state.thread = None;
                        this.focus.focus(window, cx);
                    } else if clear && let Some(thread) = &mut state.thread {
                        thread.editing = None;
                        thread.input.update(cx, |editor, cx| {
                            editor.set_value(String::new(), window, cx);
                            editor.focus(window, cx);
                        });
                    }
                    this.reload_comments(cx);
                } else {
                    toast::error(cx, t("canvas.comments.failed"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn comment_layer(&self, mut layer: Div, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let state = &self.room.comments;
        let p = cx.theme();
        if state.active {
            layer = layer.child(div().id("comment-surface").absolute().inset_0().occlude().cursor(CursorStyle::Crosshair).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_thread(this.spot_at(event.position), None, window, cx);
                }),
            ));
        }
        for item in &state.items {
            let active = state.thread.as_ref().and_then(|thread| thread.parent.as_ref()) == Some(&item.key);
            if item.resolved && !state.active && !active {
                continue;
            }
            let Some((x, y)) = self.comment_position(&item.spot) else { continue };
            if x < -32. || x > self.size.0 || y < 0. || y > self.size.1 + 32. {
                continue;
            }
            let key = item.key.clone();
            let spot = item.spot.clone();
            let name = author(item);
            layer = layer.child(
                div()
                    .id(SharedString::from(format!("comment-pin-{key}")))
                    .absolute()
                    .left(px(x))
                    .top(px(y - 32.))
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .rounded_bl(px(4.))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .occlude()
                    .cursor_pointer()
                    .when(item.resolved, |el| el.opacity(0.6))
                    .when(active, |el| el.border_1().border_color(p.accent))
                    .child(initial(&name, user_color(&item.author, p), p))
                    .tooltip(tooltip::text(t_with("canvas.comments.open", &[("name", name)])))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if active {
                                this.room.comments.thread = None;
                                cx.notify();
                            } else {
                                this.open_thread(spot.clone(), Some(key.clone()), window, cx);
                            }
                        }),
                    ),
            );
        }
        if let Some(thread) = &state.thread
            && let Some((x, y)) = self.comment_position(&thread.spot)
        {
            let root = thread.parent.as_ref().and_then(|key| state.items.iter().find(|item| item.key == *key));
            if root.is_none() {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y - 32.))
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .rounded_bl(px(4.))
                        .bg(p.accent)
                        .shadow(p.popover())
                        .child(icon("plus", 16, p.inverse)),
                );
            }
            let right = (self.size.0 - self.inspector_width() - 332.).max(12.);
            let left = if x + 40. > right { x - 328. } else { x + 40. };
            let height = if root.is_some() { 390. } else { 156. };
            let top = if y + height > self.size.1 { y - height } else { y };
            layer = layer.child(
                self.comment_panel(thread, root, cx)
                    .absolute()
                    .left(px(left.clamp(12., right)))
                    .top(px(top.clamp(12., (self.size.1 - height - 12.).max(12.)))),
            );
        }
        layer
    }

    fn comment_panel(&self, thread: &Thread, root: Option<&Comment>, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let mut panel = div()
            .id("comment-panel")
            .w(px(320.))
            .v_flex()
            .rounded(px(16.))
            .shadow(p.popover())
            .bg(p.surface)
            .text_color(p.primary)
            .occlude()
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.room.comments.thread = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.room.comments.thread = None;
                cx.notify();
            }));
        if let Some(item) = root {
            let key = item.key.clone();
            let done = item.resolved;
            let (name, label) = if done { ("retry", "canvas.comments.reopen") } else { ("check", "canvas.comments.resolve") };
            panel = panel
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(44.))
                        .pl(px(16.))
                        .pr(px(8.))
                        .border_b_1()
                        .border_color(p.border)
                        .child(div().flex_1().t_body_strong().child(t("canvas.comments.title")))
                        .child(action("comment-resolve", name, label, p).on_click(cx.listener(move |this, _, window, cx| {
                            this.change_comment(Discussion::Resolve(key.clone(), !done), window, cx);
                        })))
                        .child(action("comment-close", "close", "common.close", p).on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_live(cx);
                            this.focus.focus(window, cx);
                        }))),
                )
                .child(
                    div().id("comment-list").max_h(px(220.)).overflow_y_scroll().track_scroll(&thread.scroll).child(
                        div()
                            .p(px(14.))
                            .v_flex()
                            .gap(px(12.))
                            .children(std::iter::once(item).chain(&item.replies).map(|entry| self.comment_message(entry, p, cx))),
                    ),
                );
        }
        let saving = self.room.comments.saving;
        let text = thread.input.read(cx).value();
        let length = text.trim().chars().count();
        let ready = (1..=2000).contains(&length) && !saving;
        let mut compose = div().p(px(12.)).when(root.is_some(), |el| el.border_t_1().border_color(p.border));
        if thread.editing.is_some() {
            compose = compose.child(
                div().h_flex().items_center().mb(px(6.)).child(div().flex_1().t_caption().child(t("canvas.comments.edit"))).child(
                    action("comment-cancel-edit", "close", "common.cancel", p).on_click(cx.listener(|this, _, window, cx| {
                        if let Some(thread) = &mut this.room.comments.thread {
                            thread.editing = None;
                            thread.input.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                            cx.notify();
                        }
                    })),
                ),
            );
        }
        panel.child(
            compose.child(
                div()
                    .h_flex()
                    .items_end()
                    .p(px(6.))
                    .rounded(px(12.))
                    .bg(p.surface_hover)
                    .child(div().flex_1().min_w_0().child(Textarea::new(&thread.input).appearance(false).bordered(false).disabled(saving)))
                    .when(length > 2000, |el| el.child(div().t_caption().text_color(p.warning).child(format!("{length}/2000"))))
                    .child(
                        div()
                            .id("comment-send")
                            .size(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(p.primary)
                            .child(icon("arrow-up", 16, p.surface))
                            .tooltip(tooltip::text(t("canvas.comments.send")))
                            .when(!ready, |el| el.opacity(0.3))
                            .when(ready, |el| {
                                el.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.submit_comment(window, cx)))
                            }),
                    ),
            ),
        )
    }

    fn comment_message(&self, item: &Comment, p: Palette, cx: &mut Context<Self>) -> Div {
        let time = chrono::DateTime::from_timestamp_millis(item.created_at)
            .map(|date| date.with_timezone(&chrono::Local).format("%m/%d %H:%M").to_string())
            .unwrap_or_default();
        let name = author(item);
        let mut heading = div()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .child(div().flex_1().min_w_0().t_body_strong().truncate().child(name.clone()))
            .child(div().t_caption().text_color(p.tertiary).child(time));
        if item.mine && !self.room.comments.saving {
            let edit = item.key.clone();
            let remove = item.key.clone();
            let text = item.text.clone();
            heading =
                heading
                    .child(action(SharedString::from(format!("comment-edit-{edit}")), "edit", "canvas.comments.edit", p).on_click(
                        cx.listener(move |this, _, window, cx| {
                            if let Some(thread) = &mut this.room.comments.thread {
                                thread.editing = Some(edit.clone());
                                thread.input.update(cx, |editor, cx| {
                                    editor.set_value(text.clone(), window, cx);
                                    editor.focus(window, cx);
                                });
                                cx.notify();
                            }
                        }),
                    ))
                    .child(action(SharedString::from(format!("comment-delete-{remove}")), "delete", "canvas.comments.delete", p).on_click(
                        cx.listener(move |this, _, window, cx| this.change_comment(Discussion::Delete(remove.clone()), window, cx)),
                    ));
        }
        div()
            .h_flex()
            .items_start()
            .gap(px(8.))
            .child(initial(&name, user_color(&item.author, p), p))
            .child(div().v_flex().flex_1().min_w_0().child(heading).child(div().t_body().child(item.text.clone())))
    }
}

fn author(comment: &Comment) -> String {
    if comment.author.is_empty() { t("canvas.comments.closedAccount") } else { comment.author.clone() }
}
