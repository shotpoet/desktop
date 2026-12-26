//! 画布的在线成员、协同光标、评论与分享

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::canvas_live::{Peer, Room as Connection, Signal};
use tokio::sync::watch;

use super::Canvas;
use crate::i18n::t;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{icon, tooltip};

mod comments;
mod share;

#[derive(Default, PartialEq)]
struct Cursor {
    point: Option<(f32, f32)>,
    nodes: Vec<String>,
}

#[derive(Default)]
pub(super) struct Room {
    connection: Option<Connection>,
    stream: Option<Task<()>>,
    heartbeat: Option<Task<()>>,
    outgoing: Option<watch::Sender<Cursor>>,
    peers: BTreeMap<String, (Peer, Instant)>,
    point: Option<(f32, f32)>,
    online: Option<bool>,
    comments: comments::Comments,
    sharing: share::Sharing,
}

impl Canvas {
    pub(super) fn join_room(&mut self, cx: &mut Context<Self>) {
        if self.board.is_empty() || self.room.connection.is_some() {
            return;
        }
        let connection = Connection::new(self.store.read(cx).client.clone(), &self.board, &self.client_key);
        self.room.connection = Some(connection.clone());
        let mut events = connection.events();

        // 连续移动只传最后一个位置，同一时间只发一个请求
        let (outgoing, mut updates) = watch::channel(Cursor::default());
        self.room.outgoing = Some(outgoing);
        shotpoet_core::spawn(async move {
            while updates.changed().await.is_ok() {
                let (point, nodes) = {
                    let current = updates.borrow_and_update();
                    (current.point, current.nodes.clone())
                };
                let _ = connection.presence(point, &nodes).await;
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        });

        self.room.stream = Some(cx.spawn(async move |this, cx| {
            while let Some(signal) = events.recv().await {
                if this.update(cx, |this, cx| this.hear(signal, cx)).is_err() {
                    return;
                }
            }
        }));
        self.room.heartbeat = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(25)).await;
                let result = this.update(cx, |this, cx| {
                    let before = this.room.peers.len();
                    this.room.peers.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(70));
                    if before != this.room.peers.len() {
                        cx.notify();
                    }
                    if !this.room.peers.is_empty() {
                        this.announce(true);
                    }
                });
                if result.is_err() {
                    return;
                }
            }
        }));
    }

    fn hear(&mut self, signal: Signal, cx: &mut Context<Self>) {
        let join = matches!(signal, Signal::Join { .. });
        match signal {
            Signal::Connected | Signal::Sync => {
                self.room.online = Some(true);
                self.refresh_cuts(cx);
                self.refresh(cx);
                self.reload_comments(cx);
                self.announce(true);
            }
            Signal::Disconnected => {
                self.room.online = Some(false);
                self.room.peers.clear();
                self.refresh(cx);
            }
            Signal::Change => {
                self.refresh_cuts(cx);
                return self.refresh(cx);
            }
            Signal::Comments => return self.reload_comments(cx),
            Signal::Join { client, presence } | Signal::Presence { client, presence } => {
                if client == self.client_key {
                    return;
                }
                self.room.peers.insert(client, (presence, Instant::now()));
                if join {
                    self.announce(true);
                }
            }
            Signal::Leave { client } => {
                self.room.peers.remove(&client);
            }
            Signal::Workspace => {
                self.read_only = true;
                self.writes.clear();
                self.store.update(cx, |_, cx| cx.emit(crate::store::WorkspaceGone));
            }
            Signal::Other => return,
        }
        cx.notify();
    }

    pub(super) fn presence(&mut self, point: Option<(f32, f32)>, _: &mut Context<Self>) {
        self.room.point = point.map(|(x, y)| (x.round(), y.round()));
        self.announce(false);
    }

    fn announce(&self, force: bool) {
        if self.read_only || self.room.online != Some(true) || (!force && self.room.peers.is_empty()) {
            return;
        }
        let Some(sender) = &self.room.outgoing else { return };
        let selection = &self.selected[self.selected.len().saturating_sub(20)..];
        sender.send_if_modified(|cursor| {
            if !force && cursor.point == self.room.point && cursor.nodes == selection {
                return false;
            }
            cursor.point = self.room.point;
            cursor.nodes.clear();
            cursor.nodes.extend_from_slice(selection);
            true
        });
    }

    pub(super) fn dismiss_live(&mut self, cx: &mut Context<Self>) -> bool {
        if self.room.sharing.open {
            self.room.sharing.open = false;
        } else if self.room.comments.thread.take().is_none() {
            if !self.room.comments.active {
                return false;
            }
            self.room.comments.active = false;
        }
        cx.notify();
        true
    }

    pub(super) fn live_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut users = BTreeMap::new();
        for (peer, _) in self.room.peers.values() {
            users.insert(&peer.user, &peer.name);
        }
        let mut row = div().h_flex().items_center().flex_none().gap(px(2.));
        if self.room.online == Some(false) {
            row = row.child(
                div()
                    .id("canvas-reconnect")
                    .size(px(8.))
                    .mr(px(4.))
                    .rounded_full()
                    .bg(p.warning)
                    .tooltip(tooltip::text(t("canvasLive.reconnect"))),
            );
        }
        let count = users.len();
        for (index, (id, name)) in users.iter().take(3).enumerate() {
            row = row.child(
                initial(name, user_color(id, p), p)
                    .id(("canvas-peer", index))
                    .ml(px(-5.))
                    .border_1()
                    .border_color(p.surface)
                    .tooltip(tooltip::text((*name).clone())),
            );
        }
        if count > 3 {
            let names = users.values().skip(3).map(|name| name.as_str()).collect::<Vec<_>>().join(", ");
            row = row.child(
                div()
                    .id("canvas-peers-more")
                    .t_caption()
                    .text_color(p.secondary)
                    .child(format!("+{}", count - 3))
                    .tooltip(tooltip::text(names)),
            );
        }
        if !self.read_only {
            row = row
                .child(
                    action("canvas-comments", "feedback", "canvas.comments.add", p)
                        .when(self.room.comments.active, |el| el.bg(p.surface_pressed))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_comments(cx))),
                )
                .child(self.share_button(window, cx));
        }
        row.into_any_element()
    }

    pub(super) fn live_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.announce(false);
        let p = cx.theme();
        let mut layer = div().absolute().inset_0().overflow_hidden();
        for (peer, _) in self.room.peers.values() {
            let color = user_color(&peer.user, p);
            for key in &peer.nodes {
                if let Some((x, y, w, h)) = self.node_box(key) {
                    let (left, top) = self.screen(x, y);
                    let (right, bottom) = self.screen(x + w, y + h);
                    layer = layer.child(
                        div()
                            .absolute()
                            .left(px(left - 2.))
                            .top(px(top - 2.))
                            .w(px(right - left + 4.))
                            .h(px(bottom - top + 4.))
                            .rounded(px(12.))
                            .border_2()
                            .border_color(color),
                    );
                }
            }
            if let (Some(x), Some(y)) = (peer.x, peer.y) {
                let (left, top) = self.screen(x, y);
                layer = layer.child(
                    div().absolute().left(px(left - 4.)).top(px(top - 3.)).h_flex().items_start().child(icon("cursor", 20, color)).child(
                        div()
                            .mt(px(14.))
                            .ml(px(-4.))
                            .bg(color)
                            .text_color(p.inverse)
                            .rounded_full()
                            .max_w(px(160.))
                            .px(px(8.))
                            .py(px(2.))
                            .t_caption()
                            .truncate()
                            .child(peer.name.clone()),
                    ),
                );
            }
        }
        if !self.read_only {
            layer = self.comment_layer(layer, window, cx);
        }
        layer.into_any_element()
    }
}

fn user_color(id: &str, p: Palette) -> Rgba {
    let index = id.encode_utf16().fold(0, |value, letter| (value * 31 + usize::from(letter)) % 997);
    [p.accent, p.success, p.secondary, p.warning, p.primary][index % 5]
}

fn initial(name: &str, color: Rgba, p: Palette) -> Div {
    let letter = name.chars().next().unwrap_or('·').to_uppercase().to_string();
    div()
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(color)
        .text_color(p.inverse)
        .t_caption()
        .child(letter)
}

pub(super) fn action(id: impl Into<ElementId>, name: &str, label: &str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_hover))
        .child(icon(name, 16, p.secondary))
        .tooltip(tooltip::text(t(label)))
}
