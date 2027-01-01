//! 画框底色位于节点下方，标题、折叠区和缩放手柄位于上方

use super::*;
use crate::canvas::surface::named_tool;

impl Canvas {
    fn frame_press(&mut self, id: &str, part: Part, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.hand || self.space {
            return;
        }
        cx.stop_propagation();
        if self.drag.is_some() {
            return;
        }
        self.focus.focus(window, cx);
        self.panel = None;
        self.anchor = None;
        let Some(frame) = self.frames.iter().find(|f| key(f) == id) else { return };
        let editable = !self.read_only && self.realtime();
        if editable && event.click_count >= 2 && matches!(part, Part::Title | Part::Body) {
            if matches!(part, Part::Body) {
                self.change(json!({"frames":[{"key":id,"collapsed":false,"expect":{"collapsed":true}}]}), cx);
            } else {
                let old = frame["title"].as_str().unwrap_or_default().to_owned();
                self.start_rename(Panel::Frame, id.to_owned(), old, window, cx);
            }
        } else if editable && !self.auto && frame["locked"] != true && self.frame_boxes.contains_key(id) {
            let start = self.local(event.position);
            self.drag = Some(Drag::Frame(FrameDrag::new(self, frame, start, matches!(part, Part::Resize))));
        } else {
            self.pick_frame(id, cx);
        }
        cx.notify();
    }

    fn frame_area(&self, r: Rect) -> Div {
        let (x, y) = self.screen(r.x, r.y);
        div().absolute().left(px(x)).top(px(y)).w(px(r.w * self.scale)).h(px(r.h * self.scale))
    }

    // 拖动期间按松手时的归框规则标出成员即将移出的画框
    pub(in crate::canvas) fn leaving_frames(&self) -> HashSet<&str> {
        let mut leaving = HashSet::new();
        let Some(Drag::Move { original, offset: Some(_), .. }) = &self.drag else { return leaving };
        for id in original.keys() {
            let Some(node) = self.pending_move(id).or_else(|| self.node(id)) else { continue };
            let frame = frame_of(node);
            if !frame.is_empty() && !leaving.contains(frame) && self.boxes.get(id).is_some_and(|r| self.frame_at(*r) != Some(frame)) {
                leaving.insert(frame);
            }
        }
        leaving
    }

    pub(in crate::canvas) fn frame_backdrop(&self, frame: &Value, leaving: bool, p: Palette) -> Option<Div> {
        let r = *self.frame_boxes.get(key(frame))?;
        let color = live::group_color(frame["color"].as_u64().unwrap_or_default() as usize, p);
        Some(self.frame_area(r).rounded(px(12.)).border_1().border_color(color).bg(p.alpha1).when(leaving, |d| d.border_dashed()))
    }

    /// 画框右侧的「＋」，把框内的图片与视频一起作为参考来生成
    fn frame_branch(&self, id: &str, r: Rect, color: Rgba, p: Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if self.drag.is_some() || self.hand || self.space || self.commenting() || r.w * self.scale < 120. {
            return None;
        }
        let membership = self.pending_membership();
        let mut members: Vec<_> = self
            .nodes
            .iter()
            .filter(|node| manage::member_frame(node, &membership) == Some(id) && matches!(media(node), "image" | "video"))
            .filter(|node| edit::can_feed(node))
            .filter_map(|node| Some((self.boxes.get(key(node))?, key(node).to_owned())))
            .collect();
        if members.len() < 2 {
            return None;
        }
        members.sort_by(|(a, _), (b, _)| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap_or(std::cmp::Ordering::Equal));
        let members: Vec<_> = members.into_iter().map(|(_, id)| id).collect();
        let label = t_with("canvas.frames.branch", &[("count", members.len().to_string())]);
        Some(
            div()
                .id(SharedString::from(format!("frame-branch-{id}")))
                .absolute()
                .right(px(-16.))
                .top(px(r.h * self.scale / 2. - 16.))
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(p.surface)
                .border_1()
                .border_color(color)
                .shadow(p.tile())
                .hover(|d| d.bg(p.surface_hover))
                .cursor_pointer()
                .child(icon("plus", 18, p.primary))
                .tooltip(ui::tooltip::text(label))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let at = this.local(event.position());
                    this.branch_menu(members.clone(), at, false, Some(r), cx);
                })),
        )
    }

    pub(in crate::canvas) fn frame_surface(&self, f: &Value, count: usize, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let id = key(f);
        let r = *self.frame_boxes.get(id)?;
        let locked = f["locked"] == true;
        let folded = f["collapsed"] == true;
        let editable = !self.read_only && self.realtime();
        let free = editable && !locked && !self.auto;
        let color = live::group_color(f["color"].as_u64().unwrap_or_default() as usize, p);
        let name = f["title"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| t("canvas.frames.untitled"));
        let editor =
            self.manage.rename.as_ref().filter(|(panel, key, _)| *panel == Panel::Frame && key == id && self.panel != Some(Panel::Frame));
        let press = |part| {
            let id = id.to_owned();
            cx.listener(move |this, e: &MouseDownEvent, window, cx| this.frame_press(&id, part, e, window, cx))
        };
        let menu = || {
            let target = id.to_owned();
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if this.drag.is_some() || this.read_only || !this.realtime() {
                    return;
                }
                this.focus.focus(window, cx);
                this.manage.frame = target.clone();
                this.panel = Some(Panel::Frame);
                this.anchor = Some(this.local(event.position));
                cx.notify();
            })
        };
        let mut header = div()
            .id(SharedString::from(format!("frame-{id}")))
            .absolute()
            .left_0()
            .top(px(-36.))
            .max_w(px((r.w * self.scale).clamp(if editor.is_some() { 292. } else { 144. }, 360.)))
            .rounded(px(10.))
            .bg(p.surface)
            .h_flex()
            .items_center()
            .gap(px(5.))
            .h(px(30.))
            .pl(px(9.))
            .pr(px(4.))
            .t_caption_strong()
            .text_color(p.primary)
            .when(free, |h| h.cursor(CursorStyle::OpenHand))
            .on_mouse_down(MouseButton::Left, press(Part::Title))
            .child(div().flex_none().size(px(8.)).rounded_full().bg(color))
            .when(locked, |h| h.child(icon("lock", 12, p.tertiary)));
        if let Some((_, _, input)) = editor {
            header = header.child(
                ui::field::inline(input, 162., cx).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_key_down(
                    cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.manage.rename = None;
                            this.focus.focus(window, cx);
                            cx.notify();
                        }
                    }),
                ),
            );
        } else {
            header = header.child(div().min_w_0().truncate().child(name.clone()));
        }
        header = header.child(div().flex_none().text_color(p.tertiary).child(count.to_string()));
        if editable {
            let target = id.to_owned();
            let toggle = if folded { ("chevron-right", "canvas.frames.expand") } else { ("chevron-down", "canvas.frames.collapse") };
            let label = t_with("canvas.frames.menu", &[("name", name)]);
            header = header
                .on_mouse_down(MouseButton::Right, menu())
                .child(
                    tool(SharedString::from(format!("frame-collapse-{id}")), toggle.0, toggle.1, false, p)
                        .size(px(24.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener({
                            let target = target.clone();
                            move |this, _, _, cx| {
                                this.change(json!({"frames":[{"key":target,"collapsed":!folded,"expect":{"collapsed":folded}}]}), cx)
                            }
                        })),
                )
                .child(
                    named_tool(SharedString::from(format!("frame-more-{id}")), "more", label, false, p)
                        .size(px(24.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if this.manage.frame != target {
                                this.panel = None;
                            }
                            this.manage.frame = target.clone();
                            this.open_panel(Panel::Frame, window, cx);
                            this.anchor = this.panel.map(|_| this.local(event.position()));
                        })),
                );
        }
        let mut frame = self.frame_area(r).child(header);
        if folded {
            frame = frame.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.secondary)
                    .t_body_strong()
                    .when(free, |d| d.cursor(CursorStyle::OpenHand))
                    .on_mouse_down(MouseButton::Left, press(Part::Body))
                    .when(editable, |d| d.on_mouse_down(MouseButton::Right, menu()))
                    .child(t_with("canvas.frames.count", &[("count", count.to_string())])),
            );
        } else if free {
            for edge in [
                div().left_0().right_0().top(px(-5.)).h(px(10.)),
                div().left_0().right_0().bottom(px(-5.)).h(px(10.)),
                div().top_0().bottom_0().left(px(-5.)).w(px(10.)),
                div().top_0().bottom_0().right(px(-5.)).w(px(10.)),
            ] {
                frame = frame.child(
                    edge.absolute()
                        .cursor(CursorStyle::OpenHand)
                        .on_mouse_down(MouseButton::Left, press(Part::Border))
                        .on_mouse_down(MouseButton::Right, menu()),
                );
            }
            frame = frame.child(
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(MouseButton::Left, press(Part::Resize))
                    .on_mouse_down(MouseButton::Right, menu())
                    .child(div().size(px(11.)).border_r_2().border_b_2().rounded_br(px(4.)).border_color(color)),
            );
        }
        if editable && !folded && self.owner() {
            frame = frame.children(self.frame_branch(id, r, color, p, cx));
        }
        Some(frame)
    }
}

#[derive(Clone, Copy)]
enum Part {
    Title,
    Body,
    Border,
    Resize,
}
