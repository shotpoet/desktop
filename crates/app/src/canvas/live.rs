//! 画布的在线成员、协同光标、评论与分享

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::Error;
use shotpoet_core::api::canvas_live::{Peer, Room as Connection, RoomView, Signal};
use tokio::sync::watch;

use super::{Canvas, XY};
use crate::i18n::t;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{icon, tooltip};

mod comments;
mod members;
mod share;

const PRESENCE_GAP: Duration = Duration::from_millis(120);
/// 在场信息被限流且服务端没有给出等待时间时，隔该时长重发最后的位置
const PRESENCE_RETRY: Duration = Duration::from_millis(1500);
/// 断线通知在事件流中断约 5 秒后才发出，合计保留约 10 秒
const DISCONNECT_GRACE: Duration = Duration::from_secs(5);
const REJOIN_GRACE: Duration = Duration::from_secs(5);

#[derive(Default, PartialEq)]
struct Cursor {
    local: Option<XY>,
    point: Option<XY>,
    nodes: Vec<String>,
    view: Option<RoomView>,
}

#[derive(Default)]
pub(super) struct Room {
    connection: Option<Connection>,
    stream: Option<Task<()>>,
    heartbeat: Option<Task<()>>,
    peer_expiry: Option<Task<()>>,
    pull: Option<Task<()>>,
    placement: Option<Task<()>>,
    offline_poll: bool,
    retry_full: Option<bool>,
    outgoing: Option<watch::Sender<Cursor>>,
    sending: Option<Task<()>>,
    pub(super) member_tag: String,
    peers: BTreeMap<String, members::Participant>,
    members: members::Members,
    pub(super) point: Option<XY>,
    online: Option<bool>,
    comments: comments::Comments,
    sharing: share::Sharing,
}

impl Canvas {
    pub(super) fn has_peers(&self) -> bool {
        !self.room.peers.is_empty()
    }

    pub(super) fn comment_list_open(&self) -> bool {
        self.room.comments.listing.is_some()
    }

    /// 同一批无坐标节点由在线成员错峰提交，已摆放的节点由服务端拒绝覆盖
    pub(super) fn place_loose(&mut self, cx: &mut Context<Self>) {
        if self.room.placement.is_some()
            || self.room.online != Some(true)
            || self.read_only
            || self.failed
            || self.busy
            || self.loading
            || self.drag.is_some()
        {
            return;
        }
        let delay = if self.room.peers.keys().any(|id| id < &self.client_key) { 1400 } else { 450 };
        self.room.placement = Some(cx.spawn(async move |this,cx| {
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            let _ = this.update(cx, |this,cx| {
                this.room.placement = None;
                if !this.loose || this.auto || this.read_only || this.room.online != Some(true) || this.failed || this.busy || this.loading || this.drag.is_some() {
                    return;
                }
                let mut positions = serde_json::json!({});
                for n in this.nodes.iter().filter(|n| !super::layout::positioned(n)) {
                    let id = super::key(n);
                    if let Some(r) = this.boxes.get(id) {
                        positions[id] = serde_json::json!([r.x, r.y]);
                    }
                }
                this.loose = false;
                if positions.as_object().is_some_and(|items| !items.is_empty()) {
                    let body = serde_json::json!({"positions":positions,"expectMode":"free","onlyUnplaced":true,"layoutVersion":super::LAYOUT_VERSION});
                    this.send(reqwest::Method::PUT, this.endpoint("layout"), body, cx);
                }
            });
        }));
    }

    pub(super) fn poll_snapshot(&mut self, cx: &mut Context<Self>) {
        self.pull_live(Duration::from_secs(4), true, cx);
    }

    pub(super) fn poll_disconnected(&mut self, cx: &mut Context<Self>) {
        if self.room.online == Some(false) && self.room.pull.is_none() {
            self.room.offline_poll = true;
            self.pull_live(Duration::from_secs(4), false, cx);
        }
    }

    pub(super) fn join_room(&mut self, cx: &mut Context<Self>) {
        if self.board.is_empty() || self.room.connection.is_some() {
            return;
        }
        self.room.connection = Some(Connection::new(self.client(cx), &self.board, &self.client_key));
        self.update_live_access(cx);
        self.room.heartbeat = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(25)).await;
                let result = this.update(cx, |this, cx| {
                    if this.room.expire_peers(cx) {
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

    pub(super) fn update_live_access(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.room.connection.clone() else { return };
        if self.room.stream.is_some() && self.read_only == self.room.outgoing.is_none() {
            return;
        }
        // 访客升级为可编辑时，只读期间的指针和选区不随首次在场消息发出
        if self.guest && self.room.stream.is_some() && !self.read_only {
            self.room.point = None;
            self.selected.clear();
            self.card_press = None;
            self.inspector.pending_reveal = None;
            if self.panel == Some(super::Panel::Selection) {
                self.panel = None;
                self.anchor = None;
            }
            if matches!(self.drag, Some(super::Drag::Select { .. })) {
                self.drag = None;
            }
        }
        // 服务端在订阅时决定是否接收成员与评论事件，权限变化后重新加入
        self.room.online = None;
        self.room.peer_expiry = None;
        self.room.peers.clear();
        self.room.members = Default::default();
        let mut events = connection.events();
        self.room.stream = Some(cx.spawn(async move |this, cx| {
            while let Some(signal) = events.recv().await {
                if this.update(cx, |this, cx| this.hear(signal, cx)).is_err() {
                    return;
                }
            }
        }));
        if self.read_only {
            self.room.outgoing = None;
            self.room.sending = None;
            self.room.comments = Default::default();
            self.room.sharing.open = false;
            return;
        }
        // 连续移动只传最后一个位置，同一时间只发一个请求
        let (outgoing, mut updates) = watch::channel(Cursor::default());
        self.room.outgoing = Some(outgoing);
        self.room.sending = Some(cx.spawn(async move |this, cx| {
            let mut failures = 0;
            while updates.changed().await.is_ok() {
                let (point, nodes, view) = {
                    let current = updates.borrow_and_update();
                    (current.point, current.nodes.clone(), current.view)
                };
                let room = connection.clone();
                let started = Instant::now();
                let reply = shotpoet_core::spawn(async move { room.presence_with_view(point, &nodes, view).await }).await;
                match reply {
                    Ok(Err(err @ (Error::Unauthorized | Error::Status { status: 403 | 404, .. }))) => {
                        let _ = this.update(cx, |this, cx| this.check_room_access(&err, cx));
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                    }
                    Ok(Err(error)) => {
                        let limited = matches!(error, Error::RateLimited { .. });
                        let delay = match &error {
                            Error::RateLimited { retry_after: None, .. } => Some(PRESENCE_RETRY),
                            _ => super::sync::save_retry_delay(&error, failures).filter(|_| failures < 3 || limited),
                        };
                        if let Some(delay) = delay {
                            // 限流期间只保留最后一次变化，其他重试可由新状态提前接替
                            let mut newer = updates.clone();
                            tokio::select! {
                                _ = cx.background_executor().timer(delay) => {},
                                _ = newer.changed(), if !limited => {},
                            }
                            if (failures < 3 || limited) && matches!(updates.has_changed(), Ok(false)) {
                                failures += u8::from(!limited);
                                let _ = this.update(cx, |this, _| this.announce(true));
                                continue;
                            }
                        }
                    }
                    _ => {}
                }
                failures = 0;
                // 位置更新按发送时间间隔合并，等待响应的时间计入本次间隔
                let gap = PRESENCE_GAP.saturating_sub(started.elapsed());
                if !gap.is_zero() {
                    cx.background_executor().timer(gap).await;
                }
            }
        }));
    }

    fn check_room_access(&mut self, error: &Error, cx: &mut Context<Self>) {
        match error {
            Error::Unauthorized => {
                self.deny_access(cx);
                self.store.update(cx, |_, cx| cx.emit(crate::store::SessionExpired));
            }
            // 评论可能单独被删除，分享链接也可能降为只读，按画布权限决定能否继续访问
            Error::Status { status: 403 | 404, .. } => self.catch_up(cx),
            _ => {}
        }
    }

    /// 每个时间段只拉取一次，连续通知不会推迟已安排的读取
    fn pull_live(&mut self, delay: Duration, full: bool, cx: &mut Context<Self>) {
        if self.room.pull.is_some() {
            self.full_pending |= full;
            return;
        }
        self.room.pull = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.room.pull = None;
                this.room.offline_poll = false;
                this.room.retry_full = None;
                if this.realtime() {
                    this.refresh_cuts(cx);
                    if this.room.online == Some(false) {
                        this.reload_comments(cx);
                    }
                }
                this.load(full, cx);
            });
        }));
    }

    /// 重连时立即补齐中断期间的变更，限流期间沿用服务端指定的等候时间
    pub(super) fn catch_up(&mut self, cx: &mut Context<Self>) {
        let retry = self.room.retry_full.take();
        if retry.is_some() || self.room.offline_poll {
            self.room.pull = None;
            self.room.offline_poll = false;
        }
        self.pull_live(PRESENCE_GAP, retry.unwrap_or(false), cx);
    }

    pub(super) fn retry_live(&mut self, full: bool, err: Error, cx: &mut Context<Self>) {
        let (delay, retry) = match err {
            Error::RateLimited { retry_after, .. } => (retry_after.unwrap_or(60).max(1), None),
            Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500.., .. } => (4, Some(full)),
            _ => return,
        };
        self.room.pull = None;
        self.room.offline_poll = false;
        self.room.retry_full = retry;
        self.pull_live(Duration::from_secs(delay), full, cx);
    }

    /// 短暂断线保留成员，重连后只清理没有重新报到的窗口
    fn expire_peers_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.room.peer_expiry = None;
        if self.room.peers.is_empty() {
            return;
        }
        let since = Instant::now();
        self.room.peer_expiry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.room.peer_expiry = None;
                let Room { peers, members, .. } = &mut this.room;
                let before = peers.len();
                let mut lost_target = false;
                peers.retain(|client, peer| {
                    let alive = peer.seen >= since;
                    lost_target |= !alive && members.is_following(client);
                    alive
                });
                if peers.len() != before {
                    if lost_target {
                        members.disconnected(cx);
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn hear(&mut self, signal: Signal, cx: &mut Context<Self>) {
        let join = matches!(signal, Signal::Join { .. });
        match signal {
            Signal::Connected | Signal::Sync => {
                if matches!(signal, Signal::Connected) {
                    self.expire_peers_after(REJOIN_GRACE, cx);
                }
                if self.room.online == Some(false) {
                    self.wake_inspector_retry();
                }
                self.room.online = Some(true);
                self.catch_up(cx);
                self.resync_comments(cx);
                self.announce(true);
            }
            Signal::Disconnected => {
                if self.room.online != Some(false) {
                    self.expire_peers_after(DISCONNECT_GRACE, cx);
                    self.room.members.disconnected(cx);
                }
                self.room.online = Some(false);
                self.pull_live(PRESENCE_GAP, false, cx);
            }
            Signal::Denied => self.deny_access(cx),
            Signal::SessionExpired => self.check_room_access(&Error::Unauthorized, cx),
            Signal::Change => return self.pull_live(PRESENCE_GAP, false, cx),
            Signal::Comments => return self.reload_comments(cx),
            Signal::Join { client, presence } | Signal::Presence { client, presence } => {
                if self.read_only || client.is_empty() || client == self.client_key || presence.user.is_empty() {
                    return;
                }
                self.room.expire_peers(cx);
                let stopped_sharing = !join && self.room.members.stopped_sharing(&client, &presence);
                let peer = members::Participant::received(presence, &client, &self.room.peers, join);
                self.room.peers.insert(client, peer);
                if stopped_sharing {
                    self.stop_following(cx);
                } else {
                    self.room.members.resume(&self.room.peers);
                }
                if join {
                    self.announce(true);
                }
            }
            Signal::Leave { client } => {
                if self.room.peers.remove(&client).is_some() && self.room.members.is_following(&client) {
                    self.room.members.disconnected(cx);
                }
            }
            Signal::Workspace => {
                self.deny_access(cx);
                self.store.update(cx, |_, cx| cx.emit(crate::store::WorkspaceGone));
            }
            Signal::Other => return,
        }
        cx.notify();
    }

    pub(super) fn presence(&mut self, point: Option<XY>) {
        self.room.point = point;
        self.announce(false);
    }

    fn announce(&self, force: bool) {
        if self.read_only || self.room.online != Some(true) || (!force && self.room.peers.is_empty()) {
            return;
        }
        let Some(sender) = &self.room.outgoing else { return };
        let selection = &self.selected[self.selected.len().saturating_sub(20)..];
        let point = self.room.point.map(|(x, y)| {
            let (x, y) = self.world(x, y);
            (x.round(), y.round())
        });
        // 跟随期间仅广播自己的指针与选中节点
        let (width, height) = self.visible_size();
        let view = (self.room.members.following.is_none() && width > 0. && height > 0.).then(|| {
            let (x, y) = self.world(width / 2., height / 2.);
            RoomView { x, y, width: width / self.scale, height: height / self.scale }
        });
        sender.send_if_modified(|cursor| {
            // 跟随时镜头移动不代表本机指针移动
            let unchanged = if self.room.members.following.is_some() { cursor.local == self.room.point } else { cursor.point == point };
            if !force && unchanged && cursor.nodes == selection && cursor.view == view {
                return false;
            }
            cursor.local = self.room.point;
            cursor.point = point;
            cursor.view = view;
            cursor.nodes.clear();
            cursor.nodes.extend_from_slice(selection);
            true
        });
    }

    pub(super) fn dismiss_live(&mut self, cx: &mut Context<Self>) -> bool {
        if self.room.sharing.open {
            self.room.sharing.open = false;
        } else if self.room.members.open {
            self.room.members.open = false;
        } else if self.room.comments.thread.take().is_none() && self.room.comments.listing.take().is_none() {
            if self.room.members.following.is_some() {
                self.stop_following(cx);
            } else if self.room.comments.active {
                self.room.comments.active = false;
            } else {
                return false;
            }
        }
        cx.notify();
        true
    }

    pub(super) fn live_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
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
        if self.realtime() && !self.read_only {
            row = row.children(self.member_button(window, cx)).child(self.comment_button(cx));
        }
        if self.owner() && (self.realtime() || self.store.read(cx).account.workspace.is_some()) {
            row = row.child(self.share_button(window, cx));
        }
        row.into_any_element()
    }

    pub(super) fn live_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.announce(false);
        let p = cx.theme();
        let mut layer = div().absolute().inset_0().overflow_hidden();
        let now = Instant::now();
        let reduce_motion = cx.reduce_motion();
        let mut outlines = BTreeMap::<&str, Vec<&str>>::new();
        for (client, participant) in self.other_members() {
            let peer = &participant.peer;
            let color = participant.color(p);
            if self.room.members.is_following(client) {
                layer = layer.child(div().absolute().inset_0().border_2().border_color(color));
            }
            for key in &peer.nodes {
                if let Some((x, y, w, h)) = self.node_box(key) {
                    let users = outlines.entry(key).or_default();
                    if users.len() >= 3 || users.contains(&peer.user.as_str()) {
                        continue;
                    }
                    users.push(&peer.user);
                    let gap = users.len() as f32 * 2.;
                    let (left, top) = self.screen(x, y);
                    let (right, bottom) = self.screen(x + w, y + h);
                    layer = layer.child(
                        div()
                            .absolute()
                            .left(px(left - gap))
                            .top(px(top - gap))
                            .w(px(right - left + 2. * gap))
                            .h(px(bottom - top + 2. * gap))
                            .rounded(px(10. + gap))
                            .border_2()
                            .border_color(color),
                    );
                }
            }
            let point = if reduce_motion { peer.x.zip(peer.y) } else { participant.point(now) };
            if let Some((x, y)) = point {
                if !reduce_motion && participant.moving(now) {
                    window.request_animation_frame();
                }
                let (left, top) = self.screen(x, y);
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(left - 1.5))
                        .top(px(top - 1.5))
                        .h_flex()
                        .items_start()
                        .child(peer_cursor(color, p.surface))
                        .child(
                            div()
                                .mt(px(16.))
                                .ml(px(-4.))
                                .bg(color)
                                .text_color(p.inverse)
                                .rounded(px(6.))
                                .max_w(px(160.))
                                .px(px(8.))
                                .py(px(2.))
                                .t_caption()
                                .truncate()
                                .child(participant.label().to_owned()),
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

fn peer_cursor(color: Rgba, surface: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |x, y| bounds.origin + point(px(x), px(y));
            let outline = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: 1.5,
                line_join: LineJoin::Round,
                ..Default::default()
            }));
            for (mut path, paint) in [(PathBuilder::fill(), color), (outline, surface)] {
                path.move_to(at(1.5, 1.5));
                path.line_to(at(16., 8.2));
                path.line_to(at(9.6, 10.4));
                path.line_to(at(6.6, 17.));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, paint);
                }
            }
        },
    )
    .w(px(18.))
    .h(px(20.))
    .flex_none()
}

fn color_index(id: &str) -> usize {
    id.chars().fold(0, |value, letter| (value * 31 + usize::from(letter.encode_utf16(&mut [0; 2])[0])) % 997) % 7
}

pub(super) fn group_color(index: usize, p: Palette) -> Rgba {
    let colors = if p.dark {
        [0xD36A53, 0x4F9AD6, 0x45B97C, 0xBD87D3, 0xDEA23C, 0x3DBABA, 0xDB7499]
    } else {
        [0xB84F3A, 0x2E7DB9, 0x2E9B62, 0xA66BBE, 0xC98A1E, 0x1F9E9E, 0xC4587F]
    };
    rgb(colors[index % colors.len()])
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
        .rounded(px(9.))
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_hover))
        .child(icon(name, 16, p.secondary))
        .tooltip(tooltip::text(t(label)))
}
