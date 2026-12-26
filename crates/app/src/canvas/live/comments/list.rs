//! 按最近发言时间排列讨论。隐藏节点可查阅，已移除的节点不列出

use super::*;
use crate::ui::segmented::segmented;

fn latest(item: &Comment) -> &Comment {
    item.replies.last().unwrap_or(item)
}

impl Canvas {
    fn discussions(&self) -> impl Iterator<Item = &Comment> {
        self.room.comments.items.iter().filter(|item| {
            let node = &item.spot.node;
            node.is_empty() || self.boxes.contains_key(node) || self.node(node).is_some()
        })
    }

    pub(in crate::canvas::live) fn comment_button(&self, cx: &Context<Self>) -> AnyElement {
        let state = &self.room.comments;
        let count = self.discussions().filter(|item| !item.resolved).count();
        let add = state.active || (state.listing.is_none() && self.discussions().next().is_none());
        let (glyph, label) = if add { ("chat-plus", "canvas.comments.add") } else { ("feedback", "canvas.comments.list") };
        let p = cx.theme();
        action("canvas-comments", glyph, label, p)
            .relative()
            .child(state.target.track())
            .when(state.active || state.listing.is_some(), |el| el.bg(p.surface_pressed))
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
                    this.room.comments.listing = Some(count == 0);
                    this.reload_comments(cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn comment_list(&self, resolved: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut items: Vec<_> = self.discussions().filter(|item| item.resolved == resolved).collect();
        items.sort_by_key(|item| std::cmp::Reverse(latest(item).created_at));
        let height = (self.size.1 - 24.).max(120.);
        let width = (self.size.0 - 24.).clamp(160., 340.);
        let right = (self.inspector_width() + 12.).min((self.size.0 - width - 12.).max(12.));
        let this = cx.weak_entity();
        let tabs = segmented(
            "comment-status",
            vec![(false, t("canvas.comments.unresolved").into()), (true, t("canvas.comments.resolved").into())],
            &resolved,
            cx,
            move |resolved, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.room.comments.listing = Some(resolved);
                    cx.notify();
                });
            },
        );
        let target = self.room.comments.target.clone();
        div()
            .id("canvas-comment-list")
            .absolute()
            .top(px(12.))
            .right(px(right))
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
                    .child(div().flex_1().min_w_0().t_body_strong().truncate().child(format!(
                        "{} · {}",
                        t("canvas.comments.list"),
                        items.len()
                    )))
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
            .child(
                div()
                    .id(("comment-threads", usize::from(resolved)))
                    .max_h(px((height - 90.).min(480.)))
                    .overflow_y_scroll()
                    .when(items.is_empty(), |el| {
                        el.child(div().p(px(10.)).t_caption().text_color(p.tertiary).child(t(if resolved {
                            "canvas.comments.noResolved"
                        } else {
                            "canvas.comments.noOpen"
                        })))
                    })
                    .children(items.into_iter().map(|item| self.comment_row(item, p, cx))),
            )
            .into_any_element()
    }

    fn comment_row(&self, item: &Comment, p: Palette, cx: &Context<Self>) -> AnyElement {
        let last = latest(item);
        let hidden = !item.spot.node.is_empty() && !self.boxes.contains_key(&item.spot.node);
        let name = author(item);
        let key = item.key.clone();
        let spot = item.spot.clone();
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
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some((x, y)) = this.locate_comment(&spot) {
                    let center = this.center();
                    this.camera.0 += center.0 - x;
                    this.camera.1 += center.1 - y;
                    this.viewport_changed(cx);
                }
                this.open_thread(spot.clone(), Some(key.clone()), window, cx);
            }))
            .child(initial(&name, user_color(&item.author, p), p))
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
