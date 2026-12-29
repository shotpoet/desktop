//! 评论标记与讨论。附着节点时使用节点内的比例，平移和缩放只改变标记的位置

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui_kit::base::SelectableText;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use shotpoet_core::api::canvas_live::{Comment, Discussion, Spot};

use super::*;
use crate::canvas::{Rect, sync::save_retry_delay};
use crate::i18n::{local_short_time, t_with};
use crate::ui::{button, popup::BoundsCell, toast};

mod drafts;
mod list;
mod mutations;

use drafts::{Draft, Edit, ReplyTarget};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tab {
    Open,
    Resolved,
    Drafts,
}

#[derive(Default)]
pub(super) struct Comments {
    pub(super) active: bool,
    pub(super) thread: Option<Thread>,
    pub(super) listing: Option<Tab>,
    target: BoundsCell,
    items: Vec<Comment>,
    known: Option<HashSet<String>>,
    unread: HashMap<String, HashSet<String>>,
    reading: Option<Task<()>>,
    rate_limited: bool,
    pending: bool,
    read_failed: bool,
    saving: Option<Task<()>>,
    sending: Option<EntityId>,
    unconfirmed: HashMap<EntityId, mutations::Receipt>,
    check_receipts: bool,
    drafts: Vec<Draft>,
    relocate: Option<EntityId>,
    pin: Option<Pin>,
}

struct Pin {
    key: String,
    original: ReplyTarget,
    start: XY,
    offset: XY,
    current: Option<XY>,
    opened: bool,
}

pub(super) struct Thread {
    window: AnyWindowHandle,
    spot: Spot,
    parent: Option<String>,
    editing: Option<Edit>,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
    sent_reply: bool,
    check_read: bool,
    read_when_active: bool,
    close_on_save: bool,
    height: Rc<Cell<f32>>,
}

impl Thread {
    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
            || self.editing.as_ref().is_some_and(|edit| edit.input.read(cx).focus_handle(cx).is_focused(window))
    }

    fn near_bottom(&self) -> bool {
        self.scroll.max_offset().y + self.scroll.offset().y < px(32.)
    }

    fn reveal_unread(&mut self, root: &Comment, unread: &HashSet<String>) {
        if let Some(index) = std::iter::once(root).chain(&root.replies).position(|entry| unread.contains(&entry.key)) {
            self.scroll.scroll_to_top_of_item(index);
        }
    }
}

impl Comments {
    /// 当前画布第一次读取的讨论视为已读，重连时按评论标识识别队友的新发言
    fn receive(&mut self, items: Vec<Comment>, cx: &mut App) {
        let initial = self.known.is_none();
        let known = self.known.get_or_insert_with(HashSet::new);
        let previous = std::mem::take(&mut self.unread);
        for item in &items {
            let pending = previous.get(&item.key);
            let mut unread = HashSet::new();
            let mut incoming = false;
            let mut own_reply = false;
            for entry in std::iter::once(item).chain(&item.replies) {
                let new = !known.contains(&entry.key);
                if new {
                    known.insert(entry.key.clone());
                }
                own_reply |= !initial && new && entry.mine && entry.key != item.key;
                if entry.mine || initial {
                    continue;
                }
                if new || pending.is_some_and(|ids| ids.contains(&entry.key)) {
                    unread.insert(entry.key.clone());
                    incoming |= new;
                }
            }
            if let Some(thread) = &mut self.thread
                && thread.parent.as_ref() == Some(&item.key)
            {
                thread.spot = item.spot.clone();
                let active = thread.window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false);
                let follow = active && incoming && pending.is_none() && thread.editing.is_none() && thread.near_bottom();
                let sent = std::mem::take(&mut thread.sent_reply);
                thread.read_when_active |= incoming;
                if follow {
                    thread.reveal_unread(item, &unread);
                } else if (sent || (own_reply && thread.near_bottom())) && unread.is_empty() && thread.editing.is_none() {
                    // 读到末尾时跟进本人从另一端发出的回复
                    thread.scroll.scroll_to_bottom();
                }
            }
            if !unread.is_empty() {
                self.unread.insert(item.key.clone(), unread);
            }
        }
        self.items = items;
    }
}

impl Canvas {
    fn comment_color(&self, item: &Comment, p: Palette) -> Rgba {
        // 评论只提供显示名，在线同名的不同账号不能据此区分
        if !item.mine && !item.author.is_empty() {
            let mut authors = self.other_members().filter(|(_, member)| member.peer.name == item.author);
            if let Some((_, author)) = authors.next()
                && authors.all(|(_, other)| other.peer.user == author.peer.user)
            {
                return author.color(p);
            }
        }
        group_color(color_index(&item.author), p)
    }

    pub(in crate::canvas) fn has_comment_drafts(&self) -> bool {
        !self.room.comments.drafts.is_empty()
    }

    pub(in crate::canvas) fn comment_saving(&self) -> bool {
        self.room.comments.saving.is_some()
    }

    pub(in crate::canvas) fn cancel_pin(&mut self) -> bool {
        self.room.comments.pin.take().is_some()
    }

    pub(in crate::canvas) fn commenting(&self) -> bool {
        self.room.comments.active
    }

    pub(in crate::canvas) fn choose_pointer(&mut self, hand: bool, cx: &mut Context<Self>) {
        self.hand = hand;
        self.room.comments.active = false;
        self.room.comments.relocate = None;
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
        self.room.comments.relocate = None;
        self.room.comments.thread = None;
        self.room.comments.pin = None;
        if self.room.comments.active {
            self.hand = false;
            self.reload_comments(cx);
        }
        cx.notify();
    }

    pub(in crate::canvas) fn reload_comments(&mut self, cx: &mut Context<Self>) {
        self.read_comments(0, cx);
    }

    // 重连或写入结束时直接读取最新讨论，保留服务端指定的限流等待
    pub(super) fn resync_comments(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.room.comments;
        if !state.rate_limited {
            state.reading = None;
            state.pending = false;
            self.reload_comments(cx);
        }
    }

    fn read_comments(&mut self, attempt: u8, cx: &mut Context<Self>) {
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
                    state.read_failed = true;
                    cx.notify();
                    if let Ok(Err(err)) = &result
                        && (attempt < 3 || matches!(err, Error::RateLimited { .. }))
                        && let Some(delay) = save_retry_delay(err, attempt)
                    {
                        // 等待期间的通知由下一次完整读取覆盖，评论写入不会自动重发
                        state.rate_limited = matches!(err, Error::RateLimited { .. });
                        state.reading = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(delay).await;
                            let _ = this.update(cx, |this, cx| {
                                this.room.comments.reading = None;
                                this.room.comments.rate_limited = false;
                                this.room.comments.pending = false;
                                this.read_comments(attempt.saturating_add(1), cx);
                            });
                        }));
                    } else if let Ok(Err(err @ (Error::Unauthorized | Error::Status { status: 403 | 404, .. }))) = result {
                        this.check_room_access(&err, cx);
                    } else if pending {
                        this.reload_comments(cx);
                    }
                    return;
                };
                state.read_failed = false;
                if let Some(pin) = &state.pin
                    && !items.iter().any(|item| item.key == pin.key && pin.original.matches(item))
                {
                    if pin.current.is_some() {
                        toast::error(cx, t("canvasComments.changed"));
                    }
                    state.pin = None;
                }
                state.receive(items, cx);
                state.check_receipts = !state.unconfirmed.is_empty();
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
        // 与网页的 `Math.round` 一致，负半整数向正方向取整
        let snap = |value: f32| (f64::from(value) + 0.5).floor() as f32;
        Spot { node: String::new(), x: snap(x), y: snap(y) }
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
        if self.comment_saving() {
            return;
        }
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
        if self.comment_position(&pin.original.spot).is_none() {
            if pin.current.is_some() {
                toast::error(cx, t("canvasComments.changed"));
            }
            cx.notify();
            return;
        }
        if let Some((x, y)) = pin.current {
            if x >= 0. && x < self.size.0 - self.inspector_width() && y >= 0. && y <= self.size.1 {
                let spot = self.spot_at((x, y));
                if spot != pin.original.spot {
                    self.change_comment(Discussion::Move(pin.key, spot), window, cx);
                }
            }
        } else if pin.opened {
            self.room.comments.thread = None;
            self.focus.focus(window, cx);
        } else {
            self.open_thread(pin.original.spot, Some(pin.key), None, window, cx);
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
        Self::watch_comment_submission(&input, window, cx);
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.submit_comment(input, None, window, cx),
            InputEvent::Change => {
                this.room.comments.remember(input, None, cx);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        input
    }

    fn check_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.room.comments;
        let Some(thread) = &state.thread else { return };
        let node = &thread.spot.node;
        let root = thread.parent.as_ref().and_then(|key| state.items.iter().find(|item| item.key == *key));
        let gone = thread.parent.is_some() && root.is_none() || (!node.is_empty() && self.node(node).is_none());
        let lost_edit = thread.editing.as_ref().is_some_and(|edit| {
            root.is_none_or(|item| {
                !std::iter::once(item).chain(&item.replies).any(|entry| entry.key == edit.key && entry.mine && entry.deletable)
            })
        });
        if !gone && !lost_edit {
            return;
        }
        if state.drafts.iter().any(|draft| draft.belongs_to(thread, gone)) {
            toast::error(cx, t("canvasComments.detached"));
        }
        if gone {
            if thread.focused(window, cx) {
                self.focus.focus(window, cx);
            }
            self.room.comments.thread = None;
        } else if let Some(thread) = &mut self.room.comments.thread
            && let Some(edit) = thread.editing.take()
            && edit.input.read(cx).focus_handle(cx).is_focused(window)
        {
            thread.input.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    // 长讨论读到当前完整显示的最后一条，再打开时继续定位到首条未读
    fn check_comment_read(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.room.comments;
        let Some(thread) = &state.thread else { return };
        let Some(key) = thread.parent.clone() else { return };
        let Some(shown) = state.unread.get(&key).cloned() else { return };
        let opened = thread.input.entity_id();
        cx.on_next_frame(window, move |this, window, cx| {
            let state = &mut this.room.comments;
            let Some(thread) = &mut state.thread else { return };
            if thread.input.entity_id() != opened || thread.parent.as_ref() != Some(&key) {
                return;
            }
            if thread.editing.is_some() || !window.is_window_active() {
                thread.read_when_active = true;
                return;
            }
            let Some(root) = state.items.iter().find(|item| item.key == key) else { return };
            if thread.scroll.bounds().size.height <= px(0.) || thread.scroll.children_count() != root.replies.len() + 1 {
                return;
            }
            let Some(unread) = state.unread.get_mut(&key) else { return };
            let count = unread.len();
            let (last, overflow) = thread.scroll.logical_scroll_bottom();
            let read = last + usize::from(overflow <= px(0.));
            for entry in std::iter::once(root).chain(&root.replies).take(read) {
                // 排版后到达的回复留给下一次阅读
                if shown.contains(&entry.key) {
                    unread.remove(&entry.key);
                }
            }
            if unread.is_empty() {
                state.unread.remove(&key);
            } else if count == unread.len() {
                return;
            }
            cx.notify();
        });
    }

    pub(super) fn comment_layer(&mut self, mut layer: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if std::mem::take(&mut self.room.comments.check_receipts) {
            self.recover_comments(window, cx);
        }
        self.check_thread(window, cx);
        // 切回画布或结束编辑时只核对可见消息，保持当前阅读位置
        if let Some(thread) = &mut self.room.comments.thread
            && thread.editing.is_none()
            && (thread.check_read || (thread.read_when_active && window.is_window_active()))
        {
            thread.check_read = false;
            thread.read_when_active = false;
            self.check_comment_read(window, cx);
        }
        let state = &self.room.comments;
        let p = cx.theme();
        if state.active {
            layer = layer.child(div().id("comment-surface").absolute().inset_0().occlude().cursor(CursorStyle::Crosshair).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.stop_following(cx);
                    this.open_thread(this.spot_at(this.local(event.position)), None, None, window, cx);
                }),
            ));
            if state.relocate.is_some() {
                layer = layer.child(
                    div().absolute().top(px(14.)).left(px(12.)).right(px(self.inspector_width() + 12.)).flex().justify_center().child(
                        div()
                            .bg(p.surface)
                            .shadow(p.popover())
                            .rounded(px(12.))
                            .p(px(10.))
                            .t_caption()
                            .text_color(p.primary)
                            .child(t("canvasComments.place")),
                    ),
                );
            }
        }
        let raised = state.pin.as_ref().map(|pin| &pin.key).or_else(|| state.thread.as_ref()?.parent.as_ref());
        let mut front = None;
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
            let marker = div()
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
                .child(initial(&name, self.comment_color(item, p), p))
                .when(state.unread.contains_key(&item.key), |el| el.child(unread_dot(p).right(px(-1.)).top(px(-1.))))
                .tooltip(tooltip::text(t_with("canvas.comments.open", &[("name", name)])))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let Some(item) = this.room.comments.items.iter().find(|item| item.key == key && item.spot == spot) else {
                            return;
                        };
                        let original = ReplyTarget::new(item);
                        this.stop_following(cx);
                        this.focus.focus(window, cx);
                        let start = this.local(event.position);
                        this.room.comments.pin = Some(Pin {
                            key: key.clone(),
                            original,
                            start,
                            offset: (start.0 - x, start.1 - y),
                            current: None,
                            opened: active,
                        });
                        cx.notify();
                    }),
                );
            if raised == Some(&item.key) {
                front = Some(marker);
            } else {
                layer = layer.child(marker);
            }
        }
        layer.children(front)
    }

    pub(in crate::canvas) fn comment_popovers(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.room.comments;
        if self.read_only || (state.listing.is_none() && state.thread.is_none() && state.pin.is_none()) {
            return None;
        }
        let p = cx.theme();
        let mut layer = div().absolute().inset_0().overflow_hidden();
        if let Some(tab) = state.listing {
            layer = layer.child(self.comment_list(tab, cx));
        }
        if let Some(thread) = &state.thread {
            let at = self.locate_comment(&thread.spot);
            let root = thread.parent.as_ref().and_then(|key| state.items.iter().find(|item| item.key == *key));
            if root.is_none()
                && let Some((x, y)) = self.comment_position(&thread.spot)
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
            let area = self.overlay_area();
            let width = area.w.min(320.);
            let right = area.x + area.w - width;
            let height = thread.height.get().min(area.h);
            let center = ((right + area.x) / 2., area.y + (area.h - height) / 2.);
            let (left, top) = match at {
                Some((x, y)) if x + 40. <= right => (x + 40., y - 32.),
                Some((x, y)) if x - width >= area.x + 8. => (x - width - 8., y - 32.),
                Some((_, y)) => (center.0, if y + 8. + height <= area.y + area.h { y + 8. } else { y - 40. - height }),
                None => center,
            };
            let place = self.place_overlay(
                area,
                Rect {
                    x: left.clamp(area.x, right.max(area.x)),
                    y: top.clamp(area.y, (area.y + area.h - height).max(area.y)),
                    w: width,
                    h: height,
                },
            );
            layer = layer.child(
                self.comment_panel(thread, root, cx)
                    .absolute()
                    .w(px(width))
                    .max_h(px(area.h))
                    .overflow_y_scroll()
                    .left(px(place.x))
                    .top(px(place.y)),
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
        Some(layer)
    }

    fn comment_panel(&self, thread: &Thread, root: Option<&Comment>, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let pin = root.and_then(|item| self.comment_position(&item.spot));
        let height = thread.height.clone();
        let opened = thread.input.entity_id();
        let mut panel = div()
            .id("comment-panel")
            .v_flex()
            .rounded(px(16.))
            .shadow(p.popover())
            .bg(p.surface)
            .text_color(p.primary)
            .occlude()
            .cursor_default()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let measured = f32::from(bounds.size.height);
                        if (height.replace(measured) - measured).abs() >= 1. {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.room.comments.thread.as_ref().is_some_and(|thread| {
                        thread.input.read(cx).is_composing()
                            || thread.editing.as_ref().is_some_and(|edit| edit.input.read(cx).is_composing())
                    }) {
                        return;
                    }
                    this.room.comments.thread = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let Some(thread) = &this.room.comments.thread else { return };
                if thread.input.entity_id() != opened {
                    return;
                }
                if let Some((left, bottom)) = pin {
                    let (x, y) = this.local(event.position);
                    if (left..=left + 32.).contains(&x) && (bottom - 32.0..=bottom).contains(&y) {
                        return;
                    }
                }
                if thread.focused(window, cx) {
                    this.focus.focus(window, cx);
                }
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
                        .child(div().flex_1().min_w_0().truncate().t_body_strong().child(t("canvas.comments.title")))
                        .when(!item.spot.node.is_empty() && !self.boxes.contains_key(&item.spot.node), |el| {
                            el.child(div().t_caption().text_color(p.tertiary).truncate().child(t("canvas.comments.hidden")))
                        })
                        .when(self.room.comments.unread.contains_key(&item.key), |el| {
                            el.child(button::outline("comment-latest", t("canvasComments.latest")).small().on_click(cx.listener(
                                |this, _, _, cx| {
                                    let state = &mut this.room.comments;
                                    if let Some(thread) = &state.thread
                                        && let Some(key) = &thread.parent
                                    {
                                        thread.scroll.scroll_to_bottom();
                                        state.unread.remove(key);
                                        cx.notify();
                                    }
                                },
                            )))
                        })
                        .when(self.locate_comment(&item.spot).is_some(), |el| {
                            el.child(
                                action("comment-locate", "zoom-focus", "canvasComments.locate", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.locate_thread(false, cx))),
                            )
                        })
                        .when(!self.comment_saving(), |el| {
                            el.child(action("comment-resolve", name, label, p).on_click(cx.listener(move |this, _, window, cx| {
                                this.change_comment(Discussion::Resolve(key.clone(), !done), window, cx);
                            })))
                        })
                        .child(action("comment-close", "close", "common.close", p).on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_live(cx);
                            this.focus.focus(window, cx);
                        }))),
                )
                .child(
                    div()
                        .id("comment-list")
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .track_scroll(&thread.scroll)
                        .px(px(16.))
                        .py(px(12.))
                        .v_flex()
                        .gap(px(16.))
                        .children(std::iter::once(item).chain(&item.replies).map(|entry| self.comment_message(entry, thread, p, cx)))
                        .on_scroll(cx.listener(|this, _, window, cx| this.check_comment_read(window, cx))),
                );
        }
        let changed = root.and_then(|item| self.room.comments.reply_changed(thread, item).map(|base| (item, base.spot != item.spot)));
        panel.when(self.room.comments.read_failed, |el| el.child(self.comment_retry(cx))).child(
            div()
                .v_flex()
                .flex_none()
                .p(px(12.))
                .gap(px(6.))
                .when(root.is_some(), |el| el.border_t_1().border_color(p.border))
                .when(root.is_none() && self.comment_position(&thread.spot).is_none(), |el| {
                    el.child(div().t_caption().text_color(p.secondary).child(t("canvasComments.hiddenDraft")))
                })
                .when_some(changed, |el, (item, moved)| el.child(self.reply_review(&thread.input, item, moved, cx)))
                .child(self.comment_composer(&thread.input, false, changed.is_some(), cx)),
        )
    }

    fn reply_review(&self, input: &Entity<TextareaState>, item: &Comment, moved: bool, cx: &Context<Self>) -> Div {
        let reviewed = ReplyTarget::new(item);
        let warning = if moved { "canvasComments.replyMoved" } else { "canvasComments.replyChanged" };
        let label = if item.resolved { "canvasComments.reopenReply" } else { "canvasComments.replyAnyway" };
        let valid = (1..=2000).contains(&input.read(cx).value().trim().chars().count());
        let input = input.clone();
        div().v_flex().gap(px(4.)).child(div().t_caption().text_color(cx.theme().warning).child(t(warning))).child(
            div()
                .h_flex()
                .flex_wrap()
                .gap(px(4.))
                .child(button::outline("comment-review", t("canvasComments.review")).small().on_click(cx.listener(|this, _, _, cx| {
                    this.locate_thread(true, cx);
                })))
                .child(
                    button::dark("comment-reply-anyway", t(label))
                        .small()
                        .disabled(self.comment_saving() || !valid)
                        .on_click(cx.listener(move |this, _, window, cx| this.submit_comment(&input, Some(&reviewed), window, cx))),
                ),
        )
    }

    fn comment_retry(&self, cx: &Context<Self>) -> Div {
        let reading = self.room.comments.reading.is_some();
        div()
            .h_flex()
            .h(px(36.))
            .px(px(10.))
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().t_caption().truncate().text_color(cx.theme().warning).child(t("canvasComments.loadFailed")))
            .child(
                button::outline("comment-retry", t(if reading { "canvasGeneration.retrying" } else { "common.retry" }))
                    .small()
                    .disabled(reading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload_comments(cx);
                        cx.notify();
                    })),
            )
    }

    fn comment_composer(&self, input: &Entity<TextareaState>, edit: bool, conflict: bool, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let length = input.read(cx).value().trim().chars().count();
        let ready = (1..=2000).contains(&length) && !self.comment_saving() && !conflict;
        let input = input.clone();
        div()
            .h_flex()
            .items_end()
            .p(px(6.))
            .rounded(px(12.))
            .bg(p.surface_hover)
            .child(div().flex_1().min_w_0().child(Textarea::new(&input).appearance(false).bordered(false)))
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
                        el.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.submit_comment(&input, None, window, cx)))
                    }),
            )
    }

    fn comment_message(&self, item: &Comment, thread: &Thread, p: Palette, cx: &Context<Self>) -> Div {
        let name = author(item);
        let editing = thread.editing.as_ref().filter(|edit| edit.key == item.key);
        let mut heading = div()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .when(
                thread.parent.as_ref().and_then(|key| self.room.comments.unread.get(key)).is_some_and(|ids| ids.contains(&item.key)),
                |el| el.child(div().size(px(9.)).relative().flex_none().child(unread_dot(p))),
            )
            .child(div().min_w_0().t_body_strong().truncate().child(name.clone()))
            .child(div().flex_1().min_w_0().t_caption().truncate().text_color(p.tertiary).child(comment_time(item)));
        if item.deletable && self.room.comments.saving.is_none() {
            if editing.is_some() {
                heading = heading.child(
                    action("comment-cancel-edit", "close", "common.cancel", p)
                        .on_click(cx.listener(|this, _, window, cx| this.room.comments.finish_edit(window, cx))),
                );
            } else {
                let mut actions = div().h_flex().opacity(0.).group_hover("comment-entry", |el| el.opacity(1.));
                if item.mine {
                    let edit = item.key.clone();
                    actions = actions.child(
                        action(SharedString::from(format!("comment-edit-{edit}")), "edit", "canvas.comments.edit", p)
                            .on_click(cx.listener(move |this, _, window, cx| this.start_edit(&edit, window, cx))),
                    );
                }
                let remove = item.key.clone();
                actions = actions.child(
                    action(SharedString::from(format!("comment-delete-{remove}")), "delete", "canvas.comments.delete", p).on_click(
                        cx.listener(move |this, _, window, cx| this.change_comment(Discussion::Delete(remove.clone()), window, cx)),
                    ),
                );
                heading = heading.child(actions);
            }
        }
        let body = if let Some(edit) = editing {
            let proposed = edit.input.read(cx).value();
            let conflict = edit.base != item.text && proposed.trim() != item.text;
            let valid = (1..=2000).contains(&proposed.trim().chars().count());
            div().v_flex().gap(px(6.)).child(self.comment_composer(&edit.input, true, conflict, cx)).when(conflict, |el| {
                let latest = item.text.clone();
                el.child(div().t_caption().text_color(p.warning).child(t("canvasInspector.conflict")))
                    .child(
                        div().t_body().cursor_text().text_color(p.secondary).child(SelectableText::new("comment-changed", latest.clone())),
                    )
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .child(
                                button::dark("comment-keep-mine", t("canvasInspector.mine"))
                                    .small()
                                    .disabled(self.comment_saving() || !valid)
                                    .on_click(cx.listener(move |this, _, window, cx| this.keep_comment_edit(&latest, window, cx))),
                            )
                            .child(
                                button::outline("comment-use-theirs", t("canvasInspector.theirs"))
                                    .small()
                                    .disabled(self.comment_saving())
                                    .on_click(cx.listener(|this, _, window, cx| this.room.comments.finish_edit(window, cx))),
                            ),
                    )
            })
        } else {
            div()
                .t_body()
                .cursor_text()
                .child(SelectableText::new(SharedString::from(format!("comment-text-{}", item.key)), item.text.clone()))
        };
        div()
            .group("comment-entry")
            .h_flex()
            .flex_none()
            .items_start()
            .gap(px(8.))
            .child(initial(&name, self.comment_color(item, p), p))
            .child(div().v_flex().flex_1().min_w_0().child(heading).child(body))
    }
}

fn unread_dot(p: Palette) -> Div {
    div().absolute().size(px(9.)).rounded_full().border_1().border_color(p.surface).bg(p.accent)
}

fn comment_time(item: &Comment) -> String {
    chrono::DateTime::from_timestamp_millis(item.created_at)
        .map(|date| local_short_time(date.with_timezone(&chrono::Local)))
        .unwrap_or_default()
}

fn author(comment: &Comment) -> String {
    if comment.author.is_empty() { t("canvas.comments.closedAccount") } else { comment.author.clone() }
}
