//! 按最近发言时间排列讨论。隐藏节点可查阅，已移除的节点不列出

use super::*;
use crate::ui::segmented::segmented;

fn latest(item: &Comment) -> &Comment {
    item.replies.last().unwrap_or(item)
}

impl Canvas {
    pub(super) fn discussions(&self) -> impl Iterator<Item = &Comment> {
        self.room.comments.items.iter().filter(|item| {
            let node = &item.spot.node;
            node.is_empty() || self.boxes.contains_key(node) || self.node(node).is_some()
        })
    }

    fn show_discussion(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spot = self.discussions().find(|item| item.key == key).map(|item| item.spot.clone());
        let Some(spot) = spot else { return };
        self.center_comment(&spot, cx);
        self.open_thread(spot, Some(key.to_owned()), None, window, cx);
    }

    pub(in crate::canvas::live) fn comment_button(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = &self.room.comments;
        let count = self.discussions().filter(|item| !item.resolved).count();
        let empty = self.discussions().next().is_none();
        let unread = !state.unread.is_empty() && self.discussions().any(|item| state.unread.contains_key(&item.key));
        let add = state.active || (state.listing.is_none() && empty && state.drafts.is_empty() && !state.read_failed);
        if add && !state.active {
            return None;
        }
        let (glyph, label) = if add { ("chat-plus", "canvas.comments.add") } else { ("feedback", "canvas.comments.list") };
        let p = cx.theme();
        let button = crate::canvas::frame::bar_button("canvas-comments", glyph, t(label), false, p)
            .child(state.target.track())
            .when(state.active || state.listing.is_some(), |el| el.bg(p.surface_pressed))
            .when(unread, |el| el.child(unread_dot(p).top(px(-1.)).left(px(-1.))))
            .when(count > 0, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(-2.))
                        .right(px(-2.))
                        .h(px(14.))
                        .min_w(px(14.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .t_label()
                        .text_color(p.inverse)
                        .bg(p.accent)
                        .child(if count > 99 { "99+".to_owned() } else { count.to_string() }),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                if add {
                    this.toggle_comments(cx);
                    return;
                }
                this.panel = None;
                this.room.comments.thread = None;
                if this.room.comments.listing.take().is_none() {
                    this.room.comments.listing = Some(if empty && this.has_comment_drafts() {
                        Tab::Drafts
                    } else if count == 0 && !empty {
                        Tab::Resolved
                    } else {
                        Tab::Open
                    });
                    this.reload_comments(cx);
                }
                cx.notify();
            }))
            .into_any_element();

        Some(button)
    }

    pub(super) fn comment_list(&self, tab: Tab, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let state = &self.room.comments;
        let unread = self.discussions().filter(|item| state.unread.contains_key(&item.key)).max_by_key(|item| latest(item).created_at);
        let mut items: Vec<_> = self.discussions().filter(|item| item.resolved == (tab == Tab::Resolved)).collect();
        items.sort_by_key(|item| std::cmp::Reverse(latest(item).created_at));
        let count = if tab == Tab::Drafts { state.drafts.len() } else { items.len() };
        let area = self.overlay_area();
        let height = self.map_bounds().map_or(area.h, |map| (map.y - area.y - 12.).max(220.).min(area.h));
        let width = area.w.min(340.);
        let mut place = self.place_overlay(area, Rect { x: area.x + area.w - width, y: area.y, w: width, h: height.min(610.) });
        if let Some(tools) = self.floating_tools().filter(|r| place.overlaps(*r)) {
            let above = tools.y - place.y - 12.;
            let below = tools.y + tools.h + 12.;
            let room = place.y + place.h - below;
            if above >= 200. && above >= room {
                place.h = above;
            } else if room >= 180. {
                place.y = below;
                place.h = room;
            }
        }
        let this = cx.weak_entity();
        let mut options = vec![(Tab::Open, t("canvas.comments.unresolved").into()), (Tab::Resolved, t("canvas.comments.resolved").into())];
        if !state.drafts.is_empty() {
            options.push((Tab::Drafts, t("canvasComments.drafts").into()));
        }
        let tabs = segmented("comment-status", options, &tab, cx, move |tab, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.room.comments.listing = Some(tab);
                cx.notify();
            });
        });
        let target = self.room.comments.target.clone();
        div()
            .id("canvas-comment-list")
            .absolute()
            .top(px(place.y))
            .left(px(place.x))
            .w(px(width))
            .v_flex()
            .p(px(6.))
            .rounded(px(16.))
            .shadow(p.popover())
            .bg(p.surface)
            .text_color(p.primary)
            .occlude()
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if !target.get().contains(&event.position) {
                    this.room.comments.listing = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(10.))
                    .h(px(38.))
                    .child(div().flex_1().min_w_0().t_body_strong().truncate().child(format!("{} · {}", t("canvas.comments.list"), count)))
                    .when_some(unread, |el, item| {
                        let key = item.key.clone();
                        el.child(
                            action("comment-next-unread", "bell", "canvasComments.nextUnread", p)
                                .on_click(cx.listener(move |this, _, window, cx| this.show_discussion(&key, window, cx))),
                        )
                    })
                    .child(action("comment-add", "chat-plus", "canvas.comments.add", p).on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.toggle_comments(cx);
                    })))
                    .child(action("comment-list-close", "close", "common.close", p).on_click(cx.listener(|this, _, window, cx| {
                        this.room.comments.listing = None;
                        this.focus.focus(window, cx);
                        cx.notify();
                    }))),
            )
            .child(tabs)
            .when(state.read_failed, |el| el.child(self.comment_retry(cx)))
            .child(
                div()
                    .id(("comment-threads", tab as usize))
                    .max_h(px((place.h - 90. - if state.read_failed { 36. } else { 0. }).clamp(46., 480.)))
                    .overflow_y_scroll()
                    .when(count == 0 && !state.read_failed, |el| {
                        el.child(div().p(px(10.)).t_caption().text_color(p.tertiary).child(t(if tab == Tab::Resolved {
                            "canvas.comments.noResolved"
                        } else {
                            "canvas.comments.noOpen"
                        })))
                    })
                    .map(|el| {
                        if tab == Tab::Drafts {
                            el.children(state.drafts.iter().rev().map(|draft| self.draft_row(draft, p, cx)))
                        } else {
                            el.children(items.into_iter().map(|item| self.comment_row(item, p, cx)))
                        }
                    }),
            )
            .into_any_element()
    }

    fn comment_row(&self, item: &Comment, p: Palette, cx: &Context<Self>) -> AnyElement {
        let last = latest(item);
        let hidden = !item.spot.node.is_empty() && !self.boxes.contains_key(&item.spot.node);
        let name = author(item);
        let key = item.key.clone();
        let unread = self.room.comments.unread.get(&key).map(HashSet::len);
        div()
            .id(SharedString::from(format!("comment-row-{key}")))
            .h_flex()
            .h(px(76.))
            .items_start()
            .p(px(8.))
            .gap(px(8.))
            .rounded(px(12.))
            .cursor_pointer()
            .hover(move |el| el.bg(p.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.show_discussion(&key, window, cx)))
            .child(initial(&name, self.comment_color(item, p), p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .h_flex()
                            .h(px(24.))
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_1().min_w_0().t_body_strong().truncate().child(name))
                            .when_some(unread, |el, count| {
                                let label = if count == 1 {
                                    t("canvasComments.unread")
                                } else {
                                    t_with("canvasComments.unreadCount", &[("count", count.to_string())])
                                };
                                el.child(div().flex_none().t_label().text_color(p.accent).child(label))
                            })
                            .when(hidden, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("comment-hidden-{}", item.key)))
                                        .tooltip(tooltip::text(t("canvas.comments.hidden")))
                                        .child(icon("eye-off", 16, p.tertiary)),
                                )
                            })
                            .child(div().t_caption().text_color(p.tertiary).child(comment_time(last))),
                    )
                    .child(div().t_caption().truncate().child(item.text.clone()))
                    .when(!item.replies.is_empty(), |el| {
                        el.child(
                            div()
                                .h_flex()
                                .gap(px(4.))
                                .t_caption()
                                .text_color(p.secondary)
                                .items_center()
                                .child(icon("edit-return", 16, p.tertiary))
                                .child(div().max_w(px(90.)).truncate().child(author(last)))
                                .child(div().flex_1().min_w_0().truncate().child(last.text.clone())),
                        )
                    }),
            )
            .into_any_element()
    }
}
