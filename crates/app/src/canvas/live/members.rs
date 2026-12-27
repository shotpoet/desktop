//! 在线成员按账号合并，跟随时使用对方当前窗口的画布范围

use super::*;
use crate::i18n::t_with;
use crate::ui::popup::{self, Align, BoundsCell, Place, Side};

pub(super) struct Participant {
    pub(super) peer: Peer,
    pub(super) seen: Instant,
    start: Option<XY>,
}

impl Participant {
    pub(super) fn received(peer: Peer, previous: Option<&Self>) -> Self {
        let seen = Instant::now();
        let start = previous.and_then(|old| old.point(seen)).filter(|&point| peer.x.zip(peer.y) != Some(point));
        Self { peer, seen, start }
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

    fn view(&self) -> Option<RoomView> {
        self.peer.view.filter(|view| view.width > 0. && view.height > 0.)
    }
}

#[derive(Default)]
pub(super) struct Members {
    pub(super) open: bool,
    pub(super) following: Option<String>,
    target: BoundsCell,
    glide: Option<Glide>,
    reduce_motion: bool,
}

struct Glide {
    start: Instant,
    from: (XY, f32),
    to: (XY, f32),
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

    fn following(&self) -> Option<&Participant> {
        let client = self.room.members.following.as_ref()?;
        self.room.peers.get(client).filter(|member| self.room.member_tag.is_empty() || member.peer.user != self.room.member_tag)
    }

    pub(in crate::canvas) fn stop_following(&mut self, cx: &mut Context<Self>) {
        if self.room.members.following.take().is_some() {
            self.room.members.glide = None;
            self.announce(false);
            cx.notify();
        }
    }

    /// 镜头按缩放倍数插值，指针和选区变化不会重新开始过渡
    pub(in crate::canvas) fn sync_follow(&mut self, window: &mut Window) {
        if self.room.members.open && self.other_members().next().is_none() {
            self.room.members.open = false;
        }
        if self.room.members.following.is_none() {
            return;
        }
        let Some(view) = self.following().and_then(Participant::view) else {
            self.room.members.following = None;
            self.room.members.glide = None;
            return;
        };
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
        let step = glide.get_or_insert_with(|| Glide { start: Instant::now(), from, to });
        let progress = step.start.elapsed().as_secs_f32() / PRESENCE_GAP.as_secs_f32();
        if progress >= 1. {
            (self.camera, self.scale) = to;
            *glide = None;
            return;
        }
        let eased = 1. - (1. - progress).powi(4);
        let (origin, initial) = step.from;
        let ratio = scale / initial;
        self.scale = initial * ratio.powf(eased);
        let amount = if (ratio - 1.).abs() > 0.001 { (self.scale - initial) / (scale - initial) } else { eased };
        self.camera = interpolate(origin, camera, amount);
        window.request_animation_frame();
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
        if let Some(member) = self.following() {
            let name = &member.peer.name;
            return Some(
                button
                    .gap(px(6.))
                    .max_w(px(160.))
                    .bg(p.surface_hover)
                    .child(initial(name, user_color(name, p), p))
                    .child(div().min_w_0().t_caption().truncate().child(t_with("canvas.room.following", &[("name", name.clone())])))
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
                .is_none_or(|(_, old)| member.view().is_some() && (old.view().is_none() || member.seen > old.seen))
            {
                users.insert(&member.peer.user, (client, member));
            }
        }
        if users.is_empty() {
            return None;
        }
        for (index, (_, member)) in users.values().take(3).enumerate() {
            let name = &member.peer.name;
            button =
                button.child(initial(name, user_color(name, p), p).when(index > 0, |el| el.ml(px(-6.))).border_2().border_color(p.surface));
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
                .w(px(240.))
                .max_h(px(360.))
                .overflow_y_scroll()
                .v_flex()
                .p(px(6.))
                .rounded(px(16.))
                .shadow(p.popover())
                .bg(p.surface)
                .child(div().p(px(8.)).t_caption().text_color(p.tertiary).child(format!("{label} · {}", users.len())));
            for (index, (client, member)) in users.into_values().enumerate() {
                let client = client.to_owned();
                let name = &member.peer.name;
                let enabled = member.view().is_some();
                menu = menu.child(
                    div()
                        .id(("canvas-follow", index))
                        .h(px(38.))
                        .flex_none()
                        .h_flex()
                        .px(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(10.))
                        .text_color(p.primary)
                        .child(initial(name, user_color(name, p), p))
                        .child(div().flex_1().min_w_0().t_body().truncate().child(name.clone()))
                        .when(!enabled, |el| el.opacity(0.55))
                        .when(enabled, |el| {
                            el.cursor_pointer()
                                .hover(move |el| el.bg(p.surface_hover))
                                .child(div().t_caption().text_color(p.secondary).child(t("canvas.room.follow")))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.room.members.open = false;
                                    this.save_viewport(cx);
                                    this.room.members.reduce_motion = cx.reduce_motion();
                                    this.room.members.following = Some(client.clone());
                                    this.focus.focus(window, cx);
                                    this.announce(false);
                                    cx.notify();
                                }))
                        }),
                );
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
