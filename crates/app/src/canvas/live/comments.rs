//! 评论标记与讨论。附着节点时使用节点内的比例，平移和缩放只改变标记的位置

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use shotpoet_core::api::canvas_live::{Comment, Discussion, Spot};

use super::*;
use crate::i18n::t_with;
use crate::ui::{popup::BoundsCell, toast};

mod list;

#[derive(Default)]
pub(super) struct Comments {
    pub(super) active: bool,
    pub(super) thread: Option<Thread>,
    pub(super) listing: Option<bool>,
    target: BoundsCell,
    items: Vec<Comment>,
    reading: Option<Task<()>>,
    pending: bool,
    saving: Option<Task<()>>,
    pin: Option<Pin>,
}

struct Pin {
    key: String,
    original: Spot,
    start: XY,
    offset: XY,
    current: Option<XY>,
    opened: bool,
}

pub(super) struct Thread {
    spot: Spot,
    parent: Option<String>,
    editing: Option<(String, Entity<TextareaState>)>,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
}

impl Thread {
    fn finish_edit(&mut self, window: &mut Window, cx: &mut Context<Canvas>) {
        self.editing = None;
        self.input.update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }
}

impl Canvas {
    pub(in crate::canvas) fn cancel_pin(&mut self) -> bool {
        self.room.comments.pin.take().is_some()
    }

    pub(in crate::canvas) fn commenting(&self) -> bool {
        self.room.comments.active
    }

    pub(in crate::canvas) fn choose_pointer(&mut self, hand: bool, cx: &mut Context<Self>) {
        self.hand = hand;
        self.room.comments.active = false;
        self.room.comments.pin = None;
        self.room.comments.listing = None;
        self.room.comments.thread = None;
        self.panel = None;
        cx.notify();
    }

    pub(in crate::canvas) fn toggle_comments(&mut self, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() {
            return;
        }
        self.panel = None;
        self.room.comments.listing = None;
        self.room.comments.active = !self.room.comments.active;
        self.room.comments.thread = None;
        self.room.comments.pin = None;
        if self.room.comments.active {
            self.hand = false;
            self.reload_comments(cx);
        }
        cx.notify();
    }

    pub(super) fn reload_comments(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(connection) = self.room.connection.clone() else { return };
        // 每次返回整份讨论列表，读取期间到达的通知只排一次后续读取
        let state = &mut self.room.comments;
        if state.reading.is_some() {
            state.pending = true;
            return;
        }
        state.reading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { connection.comments().await }).await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.room.comments;
                state.reading = None;
                if this.read_only {
                    return;
                }
                let pending = std::mem::take(&mut state.pending);
                let Ok(Ok(items)) = result else {
                    if !pending && (state.active || state.thread.is_some() || state.listing.is_some()) {
                        toast::error(cx, t("canvas.comments.failed"));
                    }
                    if let Ok(Err(err @ (Error::Unauthorized | Error::Status { status: 403 | 404, .. }))) = result {
                        this.check_room_access(&err, cx);
                    } else if pending {
                        this.reload_comments(cx);
                    }
                    return;
                };
                if let Some(pin) = &state.pin
                    && !items.iter().any(|item| item.key == pin.key && item.spot == pin.original)
                {
                    state.pin = None;
                }
                if let Some(thread) = &mut state.thread
                    && let Some(key) = &thread.parent
                {
                    if let Some(item) = items.iter().find(|item| item.key == *key) {
                        thread.spot = item.spot.clone();
                        if state.items.iter().find(|entry| entry.key == *key).is_none_or(|old| old.replies.len() != item.replies.len()) {
                            thread.scroll.scroll_to_bottom();
                        }
                        if let Some((edit, _)) = &thread.editing
                            && !std::iter::once(item).chain(&item.replies).any(|entry| entry.key == *edit && entry.mine && entry.deletable)
                        {
                            thread.editing = None;
                        }
                    } else {
                        state.thread = None;
                    }
                }
                state.items = items;
                if pending {
                    this.reload_comments(cx);
                }
                cx.notify();
            });
        }));
    }

    fn spot_at(&self, (x, y): XY) -> Spot {
        let (x, y) = self.world(x, y);
        for node in self.nodes.iter().rev() {
            let Some(key) = node["key"].as_str() else { continue };
            if let Some((left, top, w, h)) = self.node_box(key)
                && w > 0.
                && h > 0.
                && (left..=left + w).contains(&x)
                && (top..=top + h).contains(&y)
            {
                return Spot { node: key.to_owned(), x: ((x - left) / w).clamp(0., 1.), y: ((y - top) / h).clamp(0., 1.) };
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

    fn locate_comment(&self, spot: &Spot) -> Option<XY> {
        self.comment_position(spot).or_else(|| {
            let frame = self.node(&spot.node)?["frame"].as_str()?;
            let rect = self.frame_boxes.get(frame)?;
            Some(self.screen(rect.x + rect.w / 2., rect.y + rect.h / 2.))
        })
    }

    fn drag_pin(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.local(position);
        let Some(pin) = &mut self.room.comments.pin else { return };
        if pin.current.is_none() && (x - pin.start.0).hypot(y - pin.start.1) < 4. {
            return;
        }
        pin.current = Some((x - pin.offset.0, y - pin.offset.1));
        self.presence(Some((x, y)));
        cx.notify();
    }

    fn release_pin(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.drag_pin(event.position, cx);
        let Some(pin) = self.room.comments.pin.take() else { return };
        if let Some((x, y)) = pin.current {
            if x >= 0. && x < self.size.0 - self.inspector_width() && y >= 0. && y <= self.size.1 {
                let spot = self.spot_at((x, y));
                if spot != pin.original {
                    self.change_comment(Discussion::Move(pin.key, spot), window, cx);
                }
            }
        } else if pin.opened {
            self.room.comments.thread = None;
            self.focus.focus(window, cx);
        } else {
            self.open_thread(pin.original, Some(pin.key), window, cx);
        }
        cx.notify();
    }

    fn comment_input(label: &str, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).submit_on_enter(true).placeholder(t(label)));
        input.update(cx, |editor, cx| {
            if let Some(text) = text {
                let end = text.len();
                editor.set_value(text, window, cx);
                editor.set_selected_range(end..end, cx);
            }
            editor.focus(window, cx);
        });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.submit_comment(input, window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        input
    }

    fn open_thread(&mut self, spot: Spot, parent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.room.comments.saving.is_some() || self.read_only {
            return;
        }
        self.room.comments.listing = None;
        let label = if parent.is_some() { "canvas.comments.reply" } else { "canvas.comments.placeholder" };
        let input = Self::comment_input(label, None, window, cx);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        self.room.comments.thread = Some(Thread { spot, parent, editing: None, input, scroll });
        cx.notify();
    }

    fn submit_comment(&mut self, input: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = &mut self.room.comments.thread else { return };
        let editor = input.read(cx);
        let text = editor.value().trim().to_owned();
        if text.is_empty() || text.chars().count() > 2000 || editor.is_composing() {
            return;
        }
        let change = if let Some((key, edit)) = &thread.editing
            && input == edit
        {
            if self
                .room
                .comments
                .items
                .iter()
                .flat_map(|item| std::iter::once(item).chain(&item.replies))
                .any(|item| item.key == *key && item.text == text)
            {
                thread.finish_edit(window, cx);
                return;
            }
            Discussion::Edit(key.clone(), text)
        } else if input != &thread.input {
            return;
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
        if self.read_only || state.saving.is_some() {
            return;
        }
        let close = match &change {
            Discussion::Post(_, _) | Discussion::Resolve(_, true) => true,
            Discussion::Delete(key) => state.thread.as_ref().and_then(|it| it.parent.as_ref()) == Some(key),
            _ => false,
        };
        let posted = matches!(change, Discussion::Post(..));
        let edit = matches!(change, Discussion::Edit(..));
        let reply = matches!(change, Discussion::Reply(..));
        state.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let result = shotpoet_core::spawn(async move { connection.discuss(change).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.room.comments;
                state.saving = None;
                if this.read_only {
                    return;
                }
                if let Ok(Ok(())) = result {
                    if posted {
                        state.active = false;
                    }
                    if close {
                        state.thread = None;
                        this.focus.focus(window, cx);
                    } else if edit && let Some(thread) = &mut state.thread {
                        thread.finish_edit(window, cx);
                    } else if reply && let Some(thread) = &mut state.thread {
                        thread.input.update(cx, |editor, cx| {
                            editor.set_value(String::new(), window, cx);
                            editor.focus(window, cx);
                        });
                    }
                    this.reload_comments(cx);
                } else {
                    if let Ok(Err(ref error)) = result {
                        this.check_room_access(error, cx);
                        if matches!(error, Error::Status { status: 403 | 404, .. }) {
                            this.reload_comments(cx);
                        }
                    }
                    toast::error(cx, t("canvas.comments.failed"));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn comment_layer(&mut self, mut layer: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.room.comments.thread.as_ref().is_some_and(|thread| {
            let key = &thread.spot.node;
            !key.is_empty() && self.node(key).is_none_or(|_| thread.parent.is_none() && !self.boxes.contains_key(key))
        }) {
            self.room.comments.thread = None;
            self.focus.focus(window, cx);
        }
        let state = &self.room.comments;
        let p = cx.theme();
        if state.active {
            layer = layer.child(div().id("comment-surface").absolute().inset_0().occlude().cursor(CursorStyle::Crosshair).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.stop_following(cx);
                    this.open_thread(this.spot_at(this.local(event.position)), None, window, cx);
                }),
            ));
        }
        for item in &state.items {
            let active = state.thread.as_ref().and_then(|thread| thread.parent.as_ref()) == Some(&item.key);
            if item.resolved && !state.active && !active {
                continue;
            }
            let moving = state.pin.as_ref().filter(|pin| pin.key == item.key).and_then(|pin| pin.current);
            let Some((x, y)) = moving.or_else(|| self.comment_position(&item.spot)) else { continue };
            if x < -32. || x > self.size.0 - self.inspector_width() || y < 0. || y > self.size.1 + 32. {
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
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if this.room.comments.saving.is_some() {
                                return;
                            }
                            this.stop_following(cx);
                            this.focus.focus(window, cx);
                            let start = this.local(event.position);
                            this.room.comments.pin = Some(Pin {
                                key: key.clone(),
                                original: spot.clone(),
                                start,
                                offset: (start.0 - x, start.1 - y),
                                current: None,
                                opened: active,
                            });
                            cx.notify();
                        }),
                    ),
            );
        }
        if let Some(resolved) = state.listing {
            layer = layer.child(self.comment_list(resolved, cx));
        }
        if let Some(thread) = &state.thread {
            let at = self.locate_comment(&thread.spot);
            let root = thread.parent.as_ref().and_then(|key| state.items.iter().find(|item| item.key == *key));
            if root.is_none()
                && let Some((x, y)) = at
            {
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
            let width = (self.size.0 - self.inspector_width() - 24.).clamp(120., 320.);
            let right = (self.size.0 - self.inspector_width() - width - 12.).max(12.);
            let height = if root.is_some() { 410. } else { 164. };
            let center = ((right + 12.) / 2., (self.size.1 - height) / 2.);
            let (left, top) = match at {
                Some((x, y)) if x + 40. <= right => (x + 40., y - 32.),
                Some((x, y)) if x - width >= 20. => (x - width - 8., y - 32.),
                Some((_, y)) => (center.0, if y + 8. + height <= self.size.1 - 12. { y + 8. } else { y - 40. - height }),
                None => center,
            };
            layer = layer.child(
                self.comment_panel(thread, root, cx)
                    .absolute()
                    .w(px(width))
                    .max_h(px((self.size.1 - 24.).max(100.)))
                    .overflow_y_scroll()
                    .left(px(left.clamp(12., right)))
                    .top(px(top.clamp(12., (self.size.1 - height - 12.).max(12.)))),
            );
        }
        if state.pin.is_some() {
            layer = layer.child(
                div()
                    .id("comment-drag")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(CursorStyle::ClosedHand)
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_pin(event.position, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::release_pin))
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.cancel_pin();
                            cx.notify();
                        }),
                    ),
            );
        }
        layer
    }

    fn comment_panel(&self, thread: &Thread, root: Option<&Comment>, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let pin = root.and_then(|item| self.comment_position(&item.spot));
        let mut panel = div()
            .id("comment-panel")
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
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if let Some((left, bottom)) = pin {
                    let (x, y) = this.local(event.position);
                    if (left..=left + 32.).contains(&x) && (bottom - 32.0..=bottom).contains(&y) {
                        return;
                    }
                }
                this.room.comments.thread = None;
                cx.notify();
            }));
        if let Some(item) = root {
            let key = item.key.clone();
            let done = item.resolved;
            let (name, label) = if done { ("retry", "canvas.comments.reopen") } else { ("check", "canvas.comments.resolve") };
            panel =
                panel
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
                            .child(div().flex_1().min_w_0().truncate().t_body_strong().child(t("canvas.comments.title")))
                            .when(!item.spot.node.is_empty() && !self.boxes.contains_key(&item.spot.node), |el| {
                                el.child(div().t_caption().text_color(p.tertiary).truncate().child(t("canvas.comments.hidden")))
                            })
                            .child(action("comment-resolve", name, label, p).on_click(cx.listener(move |this, _, window, cx| {
                                this.change_comment(Discussion::Resolve(key.clone(), !done), window, cx);
                            })))
                            .child(action("comment-close", "close", "common.close", p).on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_live(cx);
                                this.focus.focus(window, cx);
                            }))),
                    )
                    .child(
                        div().id("comment-list").max_h(px(240.)).overflow_y_scroll().track_scroll(&thread.scroll).child(
                            div().p(px(14.)).v_flex().gap(px(12.)).children(
                                std::iter::once(item).chain(&item.replies).map(|entry| self.comment_message(entry, thread, p, cx)),
                            ),
                        ),
                    );
        }
        panel.child(
            div().flex_none().p(px(12.)).when(root.is_some(), |el| el.border_t_1().border_color(p.border)).child(self.comment_composer(
                &thread.input,
                false,
                cx,
            )),
        )
    }

    fn comment_composer(&self, input: &Entity<TextareaState>, edit: bool, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let saving = self.room.comments.saving.is_some();
        let length = input.read(cx).value().trim().chars().count();
        let ready = (1..=2000).contains(&length) && !saving;
        let input = input.clone();
        div()
            .h_flex()
            .items_end()
            .p(px(6.))
            .rounded(px(12.))
            .bg(p.surface_hover)
            .child(div().flex_1().min_w_0().child(Textarea::new(&input).appearance(false).bordered(false).disabled(saving)))
            .when(length > 2000, |el| el.child(div().t_caption().text_color(p.warning).child(format!("{length}/2000"))))
            .child(
                div()
                    .id(if edit { "comment-edit-send" } else { "comment-send" })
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
                        el.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.submit_comment(&input, window, cx)))
                    }),
            )
    }

    fn comment_message(&self, item: &Comment, thread: &Thread, p: Palette, cx: &Context<Self>) -> Div {
        let name = author(item);
        let editing = thread.editing.as_ref().filter(|(key, _)| key == &item.key);
        let mut heading = div()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .child(div().flex_1().min_w_0().t_body_strong().truncate().child(name.clone()))
            .child(div().t_caption().text_color(p.tertiary).child(comment_time(item)));
        if item.deletable && self.room.comments.saving.is_none() {
            if editing.is_some() {
                heading = heading.child(action("comment-cancel-edit", "close", "common.cancel", p).on_click(cx.listener(
                    |this, _, window, cx| {
                        if let Some(thread) = &mut this.room.comments.thread {
                            thread.finish_edit(window, cx);
                        }
                    },
                )));
            } else {
                if item.mine && thread.editing.is_none() {
                    let edit = item.key.clone();
                    let text = item.text.clone();
                    heading = heading.child(
                        action(SharedString::from(format!("comment-edit-{edit}")), "edit", "canvas.comments.edit", p).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if let Some(thread) = &mut this.room.comments.thread {
                                    let input = Self::comment_input("canvas.comments.edit", Some(text.clone()), window, cx);
                                    thread.editing = Some((edit.clone(), input));
                                    cx.notify();
                                }
                            }),
                        ),
                    );
                }
                let remove = item.key.clone();
                heading = heading.child(
                    action(SharedString::from(format!("comment-delete-{remove}")), "delete", "canvas.comments.delete", p).on_click(
                        cx.listener(move |this, _, window, cx| this.change_comment(Discussion::Delete(remove.clone()), window, cx)),
                    ),
                );
            }
        }
        let body =
            if let Some((_, input)) = editing { self.comment_composer(input, true, cx) } else { div().t_body().child(item.text.clone()) };
        div()
            .h_flex()
            .items_start()
            .gap(px(8.))
            .child(initial(&name, user_color(&item.author, p), p))
            .child(div().v_flex().flex_1().min_w_0().child(heading).child(body))
    }
}

fn comment_time(item: &Comment) -> String {
    chrono::DateTime::from_timestamp_millis(item.created_at)
        .map(|date| date.with_timezone(&chrono::Local).format("%m/%d %H:%M").to_string())
        .unwrap_or_default()
}

fn author(comment: &Comment) -> String {
    if comment.author.is_empty() { t("canvas.comments.closedAccount") } else { comment.author.clone() }
}
