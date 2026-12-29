//! 在线成员按账号合并，跟随时使用对方当前窗口的画布范围

use super::*;
use crate::canvas::minimap;
use crate::canvas::surface::Glide;
use crate::i18n::t_with;
use crate::ui;
use crate::ui::popup::{self, Align, BoundsCell, Place, Side};

pub(super) struct Participant {
    pub(super) peer: Peer,
    pub(super) seen: Instant,
    view_seen: Option<Instant>,
    start: Option<XY>,
    badge: Badge,
}

#[derive(Clone)]
struct Badge {
    label: String,
    slot: usize,
}

impl Participant {
    pub(super) fn received(mut peer: Peer, client: &str, peers: &BTreeMap<String, Self>, join: bool) -> Self {
        let seen = Instant::now();
        let previous = peers.get(client).filter(|p| p.peer.user == peer.user);
        let mut view_seen = peer.view.map(|_| seen);
        // 重连的加入事件可能只带身份，后续在场消息才代表最新选区和视角
        if join && let Some(old) = previous {
            if peer.x.is_none() && peer.y.is_none() {
                peer.x = old.peer.x;
                peer.y = old.peer.y;
            }
            if peer.nodes.is_empty() {
                peer.nodes.clone_from(&old.peer.nodes);
            }
            if peer.view.is_none() {
                peer.view = old.peer.view;
                view_seen = old.view_seen;
            }
        }
        let start = previous.and_then(|old| old.point(seen)).filter(|&point| peer.x.zip(peer.y) != Some(point));
        let badge = previous
            .filter(|p| p.peer.name == peer.name)
            .or_else(|| peers.values().find(|p| p.peer.user == peer.user && p.peer.name == peer.name))
            .map(|p| p.badge.clone())
            .unwrap_or_else(|| {
                let mut label = peer.name.clone();
                let mut n = 1;
                while peers.values().any(|p| p.badge.label == label) {
                    n += 1;
                    label = format!("{} · {n}", peer.name);
                }
                let first = color_index(&peer.name);
                let slot = (0..7)
                    .map(|offset| (first + offset) % 7)
                    .find(|slot| peers.values().all(|p| p.badge.slot != *slot))
                    .unwrap_or_else(|| color_index(&peer.user));
                Badge { label, slot }
            });
        Self { peer, seen, view_seen, start, badge }
    }

    pub(super) fn label(&self) -> &str {
        &self.badge.label
    }

    pub(super) fn color(&self, p: Palette) -> Rgba {
        group_color(self.badge.slot, p)
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        self.start.is_some() && now.duration_since(self.seen) < PRESENCE_GAP
    }

    pub(super) fn point(&self, now: Instant) -> Option<XY> {
        let end = self.peer.x.zip(self.peer.y)?;
        let Some(start) = self.start else { return Some(end) };
        let progress = (now.duration_since(self.seen).as_secs_f32() / PRESENCE_GAP.as_secs_f32()).min(1.);
        Some(interpolate(start, end, progress))
    }

    pub(super) fn view(&self) -> Option<RoomView> {
        self.peer.view.filter(|view| view.width > 0. && view.height > 0.)
    }
}

#[derive(Default)]
pub(super) struct Members {
    pub(super) open: bool,
    pub(super) following: Option<Follow>,
    target: BoundsCell,
    glide: Option<Glide>,
    reduce_motion: bool,
}

pub(super) struct Follow {
    client: String,
    user: String,
    badge: Badge,
    interrupted: Option<Interruption>,
}

struct Interruption {
    fresh_after: Instant,
    priority: Option<Task<()>>,
    _timeout: Task<()>,
}

impl Interruption {
    fn timer(delay: Duration, finish: bool, cx: &Context<Canvas>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let members = &mut this.room.members;
                let Some(wait) = members.following.as_mut().and_then(|follow| follow.interrupted.as_mut()) else { return };
                // 总等待时间先到时仍优先原窗口，避免刚重连就切到同一成员的其他窗口
                if !finish {
                    wait.priority = None;
                }
                if members.resume(&this.room.peers) {
                    cx.notify();
                } else if finish {
                    this.stop_following(cx);
                }
            });
        })
    }
}

impl Members {
    pub(super) fn disconnected(&mut self, local: bool, cx: &mut Context<Canvas>) {
        self.open = false;
        self.glide = None;
        let Some(follow) = &mut self.following else { return };
        let now = Instant::now();
        let wait = follow.interrupted.get_or_insert_with(|| Interruption {
            fresh_after: now,
            priority: None,
            _timeout: Interruption::timer(Duration::from_secs(15), true, cx),
        });
        wait.fresh_after = now;
        wait.priority = (!local).then(|| Interruption::timer(DISCONNECT_GRACE, false, cx));
    }

    pub(super) fn wait_for_window(&mut self, cx: &Context<Canvas>) {
        if let Some(wait) = self.following.as_mut().and_then(|follow| follow.interrupted.as_mut()) {
            wait.priority = Some(Interruption::timer(REJOIN_GRACE, false, cx));
        }
    }

    pub(super) fn is_following(&self, client: &str) -> bool {
        self.following.as_ref().is_some_and(|follow| follow.client == client && follow.interrupted.is_none())
    }

    // 优先恢复原窗口，任一端断线后只接续重新收到的视角
    pub(super) fn resume(&mut self, peers: &BTreeMap<String, Participant>) -> bool {
        let Some(follow) = &mut self.following else { return false };
        let Some(wait) = &follow.interrupted else { return false };
        let fallback = wait.priority.is_none();
        let next = peers
            .iter()
            .filter(|(client, peer)| {
                (*client == &follow.client || fallback)
                    && peer.peer.user == follow.user
                    && peer.view().is_some()
                    && peer.view_seen.is_some_and(|at| at >= wait.fresh_after)
            })
            .max_by_key(|(client, peer)| (*client == &follow.client, peer.view_seen));
        let Some((client, peer)) = next else { return false };
        follow.client.clone_from(client);
        follow.badge.clone_from(&peer.badge);
        follow.interrupted = None;
        true
    }

    pub(super) fn stopped_sharing(&self, client: &str, peer: &Peer) -> bool {
        peer.view.is_none() && self.following.as_ref().is_some_and(|follow| follow.client == client && follow.user == peer.user)
    }
}

fn interpolate(from: XY, to: XY, ratio: f32) -> XY {
    (from.0 + (to.0 - from.0) * ratio, from.1 + (to.1 - from.1) * ratio)
}

impl Canvas {
    pub(super) fn other_members(&self) -> impl Iterator<Item = (&str, &Participant)> {
        self.room.peers.iter().filter_map(|(client, member)| {
            (self.room.member_tag.is_empty() || member.peer.user != self.room.member_tag).then_some((client.as_str(), member))
        })
    }

    pub(in crate::canvas) fn stop_following(&mut self, cx: &mut Context<Self>) {
        self.focus_glide = None;
        if self.room.members.following.take().is_some() {
            self.room.members.glide = None;
            self.announce(false);
            cx.notify();
        }
    }

    pub(in crate::canvas) fn selection_badge(&self, node: &str, p: Palette) -> Option<AnyElement> {
        let users: BTreeMap<_, _> = self
            .other_members()
            .filter(|(_, member)| member.peer.nodes.iter().any(|v| v == node))
            .map(|(_, member)| (&member.peer.user, member))
            .collect();
        if users.is_empty() {
            return None;
        }
        let names = users.values().map(|m| m.label()).collect::<Vec<_>>().join(" · ");
        let mut badge = div()
            .id("other-selections")
            .h_flex()
            .items_center()
            .tooltip(tooltip::text(format!("{}\n{names}", t("canvasLive.sharedSelection"))));
        for (i, user) in users.values().take(3).enumerate() {
            badge = badge.child(
                initial(user.label(), user.color(p), p).size(px(20.)).border_1().border_color(p.surface).when(i > 0, |d| d.ml(px(-6.))),
            );
        }
        Some(badge.into_any_element())
    }

    fn jump_to_presence(&mut self, client: &str, user: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(member) = self.room.peers.get(client).filter(|member| member.peer.user == user) else { return };
        let ids: Vec<_> = member.peer.nodes.iter().filter(|id| self.boxes.contains_key(*id)).cloned().collect();
        self.room.members.open = false;
        if !ids.is_empty() {
            self.stop_following(cx);
            self.select(ids, cx);
            self.fit(true);
            self.viewport_changed(cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::canvas) fn map_peers(&self, projection: minimap::Projection, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let now = Instant::now();
        self.other_members()
            .filter_map(|(client, member)| {
                let point = member.point(now).or_else(|| {
                    let r = member.peer.nodes.iter().find_map(|id| self.boxes.get(id))?;
                    Some((r.x + r.w * 0.5, r.y + r.h * 0.5))
                })?;
                let (x, y) = projection.point(point)?;
                let id = client.to_owned();
                let user = member.peer.user.clone();
                Some(
                    div()
                        .id(SharedString::from(format!("map-member-{id}")))
                        .absolute()
                        .left(px(x - 5.))
                        .top(px(y - 5.))
                        .size(px(10.))
                        .rounded_full()
                        .bg(member.color(p))
                        .border_1()
                        .border_color(p.surface)
                        .cursor_pointer()
                        .tooltip(ui::tooltip::text(member.label().to_owned()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(member) = this.room.peers.get(&id).filter(|m| m.peer.user == user) else { return };
                            if member.peer.nodes.iter().any(|k| this.boxes.contains_key(k)) {
                                this.jump_to_presence(&id, &user, window, cx);
                            } else if let Some(point) = member.point(Instant::now()) {
                                this.focus.focus(window, cx);
                                this.center_map(point, cx);
                            }
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// 镜头按缩放倍数插值，指针和选区变化不会重新开始过渡
    pub(in crate::canvas) fn sync_follow(&mut self, window: &mut Window) {
        if self.room.members.open && self.other_members().next().is_none() {
            self.room.members.open = false;
        }
        let Some(follow) = &mut self.room.members.following else {
            if let Some(step) = &self.focus_glide {
                if let Some(frame) = step.frame(Duration::from_millis(400), window) {
                    (self.camera, self.scale) = frame;
                } else {
                    (self.camera, self.scale) = step.to;
                    self.focus_glide = None;
                }
            }
            return;
        };
        self.focus_glide = None;
        if follow.user == self.room.member_tag {
            self.room.members.following = None;
            self.room.members.glide = None;
            return;
        }
        if follow.interrupted.is_some() {
            return;
        }
        let target = self.room.peers.get(&follow.client).filter(|peer| peer.peer.user == follow.user);
        let Some((peer, view)) = target.and_then(|peer| peer.view().map(|view| (peer, view))) else {
            self.room.members.following = None;
            self.room.members.glide = None;
            return;
        };
        if follow.badge.label != peer.badge.label || follow.badge.slot != peer.badge.slot {
            follow.badge.clone_from(&peer.badge);
        }
        let (width, height) = self.visible_size();
        let scale = (width / view.width).min(height / view.height).clamp(0.05, 8.);
        let camera = (width / 2. - view.x * scale, height / 2. - view.y * scale);
        if !camera.0.is_finite() || !camera.1.is_finite() {
            return;
        }
        let to = (camera, scale);
        let from = (self.camera, self.scale);
        if from == to || self.room.members.reduce_motion {
            (self.camera, self.scale) = to;
            self.room.members.glide = None;
            return;
        }
        let glide = &mut self.room.members.glide;
        if glide.as_ref().is_some_and(|current| current.to != to) {
            *glide = None;
        }
        let step = glide.get_or_insert_with(|| Glide::new(from, to));
        if let Some(frame) = step.frame(PRESENCE_GAP, window) {
            (self.camera, self.scale) = frame;
        } else {
            (self.camera, self.scale) = to;
            *glide = None;
        }
    }

    pub(super) fn member_button(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        let mut button = div()
            .id("canvas-members")
            .relative()
            .h_flex()
            .items_center()
            .rounded_full()
            .cursor_pointer()
            .h(px(32.))
            .px(px(4.))
            .hover(move |el| el.bg(p.surface_hover));
        if let Some(member) = &self.room.members.following {
            let name = &member.badge.label;
            let label = if member.interrupted.is_some() { "canvasLive.waiting" } else { "canvas.room.following" };
            return Some(
                button
                    .gap(px(6.))
                    .max_w(px(160.))
                    .bg(p.surface_hover)
                    .child(initial(name, group_color(member.badge.slot, p), p))
                    .child(div().min_w_0().t_caption().truncate().child(t_with(label, &[("name", name.clone())])))
                    .child(icon("close", 12, p.secondary))
                    .tooltip(tooltip::text(t("canvas.room.stop")))
                    .on_click(cx.listener(|this, _, _, cx| this.stop_following(cx)))
                    .into_any_element(),
            );
        }

        // 同一个成员打开多个页面时，优先使用最近发来可见范围的页面
        let mut users: BTreeMap<&str, (&str, &Participant)> = BTreeMap::new();
        for (client, member) in self.other_members() {
            if users
                .get(member.peer.user.as_str())
                .is_none_or(|(_, old)| member.view().is_some() && (old.view().is_none() || member.view_seen > old.view_seen))
            {
                users.insert(&member.peer.user, (client, member));
            }
        }
        if users.is_empty() {
            return None;
        }
        for (index, (_, member)) in users.values().take(3).enumerate() {
            button = button
                .child(initial(member.label(), member.color(p), p).when(index > 0, |el| el.ml(px(-6.))).border_2().border_color(p.surface));
        }
        if users.len() > 3 {
            button = button.child(
                div()
                    .ml(px(-4.))
                    .px(px(4.))
                    .rounded_full()
                    .bg(p.surface_pressed)
                    .t_caption()
                    .text_color(p.secondary)
                    .child(format!("+{}", users.len() - 3)),
            );
        }
        let label = t("canvas.room.people");
        button =
            button.tooltip(tooltip::text(label.clone())).child(self.room.members.target.track()).on_click(cx.listener(|this, _, _, cx| {
                this.room.members.open = true;
                this.room.comments.listing = None;
                cx.notify();
            }));
        if self.room.members.open {
            let mut menu = div()
                .id("canvas-members-list")
                .w(px(288.))
                .max_h((window.viewport_size().height - self.room.members.target.get().bottom() - px(28.)).clamp(px(72.), px(360.)))
                .overflow_y_scroll()
                .v_flex()
                .p(px(6.))
                .rounded(px(16.))
                .shadow(p.popover())
                .bg(p.surface)
                .child(div().p(px(8.)).t_caption().text_color(p.tertiary).child(format!("{label} · {}", users.len())));
            for (index, (client, member)) in users.into_values().enumerate() {
                let client = client.to_owned();
                let user = member.peer.user.clone();
                let name = member.label().to_owned();
                let enabled = self.room.online == Some(true) && member.view().is_some();
                let selected = member.peer.nodes.iter().filter(|id| self.boxes.contains_key(*id)).collect::<Vec<_>>();
                let mut info = div().flex_1().min_w_0().v_flex().child(div().t_body().truncate().child(name.clone()));
                let mut jump = None;
                if let Some(node) = selected.last().and_then(|id| self.node(id)) {
                    let title = super::super::edit::title(node);
                    let title = if selected.len() > 1 { format!("{title}  +{}", selected.len() - 1) } else { title };
                    info = info.child(div().t_caption().text_color(p.secondary).truncate().child(title));
                    let key = client.clone();
                    let actor = user.clone();
                    jump = Some(
                        div()
                            .id(("peer-selection", index))
                            .p(px(5.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(p.surface_pressed))
                            .tooltip(tooltip::text(t("canvasLive.jump")))
                            .child(icon("zoom-focus", 16, p.primary))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.jump_to_presence(&key, &actor, window, cx);
                            })),
                    );
                }
                // 成员顺序或同一成员的活跃窗口变化后，松开鼠标不触发新目标的操作
                let entry = div().id((ElementId::Name(user.clone().into()), client.clone())).v_flex().flex_none();
                let row = entry.child(
                    div()
                        .id(("canvas-follow", index))
                        .h(px(if jump.is_some() { 52. } else { 38. }))
                        .flex_none()
                        .h_flex()
                        .px(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(10.))
                        .text_color(p.primary)
                        .child(initial(&name, member.color(p), p))
                        .child(info)
                        .children(jump)
                        .when(enabled, |el| {
                            el.cursor_pointer()
                                .hover(move |el| el.bg(p.surface_hover))
                                .child(div().t_caption().text_color(p.secondary).child(t("canvas.room.follow")))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.room.online != Some(true) {
                                        return;
                                    }
                                    let Some(peer) = this.room.peers.get(&client).filter(|m| m.peer.user == user && m.view().is_some())
                                    else {
                                        return;
                                    };
                                    let badge = peer.badge.clone();
                                    this.room.members.open = false;
                                    this.opening = crate::canvas::Opening::Normal;
                                    this.save_viewport(cx);
                                    this.room.members.reduce_motion = cx.reduce_motion();
                                    this.room.members.following =
                                        Some(Follow { client: client.clone(), user: user.clone(), badge, interrupted: None });
                                    this.focus.focus(window, cx);
                                    this.announce(true);
                                    cx.notify();
                                }))
                        }),
                );
                menu = menu.child(row);
            }
            let this = cx.weak_entity();
            let popup = popup::popup(
                window,
                cx,
                self.room.members.target.get(),
                Place::new(Side::Below, Align::End, 12.),
                menu,
                move |window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.room.members.open = false;
                        this.focus.focus(window, cx);
                        cx.notify();
                    });
                },
            );
            button = button.bg(p.surface_hover).child(popup);
        }
        Some(button.into_any_element())
    }
}
