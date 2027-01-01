//! 节点标题行：图标、名称与更多按钮，位于卡面上方 8

use super::*;

pub(in crate::canvas) fn node_icon(node: &Value) -> &'static str {
    match media(node) {
        "text" => "text-node",
        "script" => "agent-script",
        "tool" if node["cut"].is_object() => "scissors",
        "tool" => "director",
        "video" => "clapper",
        "audio" => "music",
        _ => match node["category"].as_str() {
            Some("character") => "asset-character",
            Some("scene") => "asset-scene",
            Some("prop") => "asset-prop",
            _ => "picture",
        },
    }
}

impl Canvas {
    /// 绘制、连线避让和指针命中共用标题高度
    pub(in crate::canvas) fn header_height(&self, node: &Value, r: Rect) -> f32 {
        if self.renaming_node(node) {
            return HEAD;
        }
        if self.writing_node(node) {
            return 0.;
        }
        let min_width = if self.auto && node["kind"] == "generation" && !self.read_only { 120. } else { 52. };
        let height = HEAD * self.node_ui_scale();
        if self.scale <= 0.14
            || r.w * self.scale <= min_width
            || node["frame"].as_str().and_then(|id| self.frame_boxes.get(id)).is_some_and(|frame| (r.y - frame.y) * self.scale < height)
        {
            return 0.;
        }
        height
    }

    /// 标题右侧的更多按钮：打开节点的操作菜单
    fn header_more(&self, id: &str, selected: bool, p: Palette, cx: &Context<Self>) -> AnyElement {
        let id = id.to_owned();
        div()
            .id("node-more")
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|d| d.bg(p.surface_pressed))
            .child(icon("more-dots", 16, p.primary))
            .tooltip(ui::tooltip::text(t("canvas.tools.more")))
            .when(!selected, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                if !this.selected.contains(&id) {
                    this.select(vec![id.clone()], cx);
                }
                let (x, y) = this.local(event.position());
                this.panel = Some(if this.read_only { Panel::Selection } else { Panel::Menu });
                this.anchor = Some((x, y + 16.));
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn node_header(&self, node: &Value, groups: &[&Value], w: f32, head: f32, p: Palette, cx: &Context<Self>) -> Div {
        let id = key(node);
        let selected = self.selected.iter().any(|s| s == id);
        let editing = self.renaming_node(node);
        let factor = head / HEAD;
        let full = factor == 1. && !editing;
        let more = full && w >= 88. && self.drag.is_none() && !self.hand && !self.space && !self.commenting();
        let versions = array(&node["versions"]).len();
        let room = w - 2. - if more { 32. } else { 0. };
        let count = full && versions > 1 && room >= 140.;
        let tags = room - 108. - if count { 32. } else { 0. };

        div()
            .absolute()
            .top(px(-head))
            .w_full()
            .h(px(24. * factor))
            .pl(px(2. * factor))
            .h_flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .text_size(px(14. * factor))
            .line_height(px(20. * factor))
            .font_weight(FontWeight::MEDIUM)
            .when(factor < 1., |d| d.opacity(((self.scale - 0.14) / 0.06).clamp(0., 1.)))
            .text_color(if selected { p.accent } else { p.primary })
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .items_center()
                    .min_w_0()
                    .gap(px(8. * factor))
                    .child(icon(node_icon(node), (20. * factor).round() as u32, if selected { p.accent } else { p.secondary }))
                    .child(self.node_name(node, w, p, cx))
                    .when(full && !groups.is_empty() && tags >= 24., |d| d.child(self.group_tags(groups, tags, p, cx)))
                    .when(count, |d| d.child(div().flex_none().t_caption().text_color(p.tertiary).child(format!("×{versions}")))),
            )
            .when(more, |d| d.child(self.header_more(id, selected, p, cx)))
    }
}
