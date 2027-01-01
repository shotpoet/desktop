//! 节点标题行：图标、名称与更多按钮，位于卡面上方 8

use super::*;
use crate::ui::wash::Wash as _;

pub(in crate::canvas) fn node_icon(node: &Value) -> &'static str {
    match media(node) {
        "text" => "text-node",
        "script" => "file-script",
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

/// 画框内只区分图片与视频
fn framed_icon(node: &Value) -> &'static str {
    if media(node) == "video" { "video" } else { "picture" }
}

impl Canvas {
    /// 绘制、连线避让和指针命中共用标题高度
    pub(in crate::canvas) fn header_height(&self, node: &Value, r: Rect) -> f32 {
        if self.renaming_node(node) {
            return HEAD;
        }
        if self.writing_node(node) || self.grid_slot(node).is_some() {
            return 0.;
        }
        let min_width = if self.auto && node["kind"] == "generation" && !self.read_only { 120. } else { 52. };
        let height = HEAD * self.node_ui_scale();
        if self.scale <= 0.14 || r.w * self.scale <= min_width {
            return 0.;
        }
        // 画框内的标题不超出画框与行距，空间略小时按比例缩小，各行大小一致
        let room = node["frame"]
            .as_str()
            .and_then(|id| self.frame_boxes.get(id))
            .map_or(height, |frame| (r.y - frame.y).min(super::manage::frames::ROW) * self.scale);
        if room >= height {
            height
        } else if room >= height * 0.6 {
            room
        } else {
            0.
        }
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
            .wash(p.surface_pressed)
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

    /// 画框内的图片显示分类，视频显示时长
    fn framed_note(&self, node: &Value) -> Option<String> {
        if media(node) == "video" {
            let seconds = [&output(node)["duration"], &self.card_draft(node)["duration"]].into_iter().map(num).find(|n| *n > 0.)?;
            return Some(t_with("canvas.director.secondsValue", &[("count", seconds.round().to_string())]));
        }
        match node["category"].as_str()? {
            "character" => Some(t("canvas.mention.character")),
            "scene" => Some(t("canvas.mention.scene")),
            "prop" => Some(t("canvas.mention.prop")),
            _ => None,
        }
    }

    /// 分镜组成员左上角的序号
    pub(super) fn slot_number(&self, node: &Value, (w, h): XY, p: Palette) -> Option<AnyElement> {
        let (grid, index) = self.grid_slot(node)?;
        let factor = (w.min(h) / 140.).min(1.);
        if !grid.numbers || factor < 0.3 {
            return None;
        }
        let pictured = preview(node).is_some() || self.video_posters.get(node).is_some() || self.imports.preview(key(node)).is_some();
        Some(
            div()
                .absolute()
                .left(px(12. * factor))
                .top(px(12. * factor))
                .h(px(24. * factor))
                .px(px(if pictured { 6. } else { 4. } * factor))
                .flex()
                .items_center()
                .rounded(px(6. * factor))
                .text_size(px(13. * factor))
                .line_height(px(18. * factor))
                .map(|d| if pictured { d.bg(rgb(0x000000).opacity(0.62)).text_color(p.on_image) } else { d.text_color(p.tertiary) })
                .child(format!("{:02}", index + 1))
                .into_any_element(),
        )
    }

    pub(super) fn node_header(&self, node: &Value, groups: &[&Value], w: f32, head: f32, p: Palette, cx: &Context<Self>) -> Div {
        let id = key(node);
        let selected = !self.frame_picked() && self.selected.iter().any(|s| s == id);
        let editing = self.renaming_node(node);
        let factor = head / HEAD;
        let full = factor == 1. && !editing;
        let more = full && w >= 88. && self.drag.is_none() && !self.hand && !self.space && !self.commenting();
        let versions = array(&node["versions"]).len();
        let room = w - 2. - if more { 32. } else { 0. };
        let count = full && versions > 1 && room >= 140.;
        let tags = room - 108. - if count { 32. } else { 0. };
        let framed = self.framed_radius(node).is_some() && !editing;
        let note = framed.then(|| self.framed_note(node)).flatten().filter(|_| factor >= 0.6 && w >= 120.);
        let side = if framed { 16. } else { 20. };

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
                    .child(icon(
                        if framed { framed_icon(node) } else { node_icon(node) },
                        (side * factor).round() as u32,
                        if selected { p.accent } else { p.secondary },
                    ))
                    .child(self.node_name(node, w, p, cx))
                    .when(full && !groups.is_empty() && tags >= 24., |d| d.child(self.group_tags(groups, tags, p, cx)))
                    .when(count, |d| d.child(div().flex_none().t_caption().text_color(p.tertiary).child(format!("×{versions}")))),
            )
            .map(|d| match note {
                // 悬停时换成更多按钮
                Some(note) => d.child(
                    div()
                        .relative()
                        .flex_none()
                        .min_w(px(24. * factor))
                        .h_flex()
                        .justify_end()
                        .pr(px(2. * factor))
                        .child(
                            div()
                                .text_size(px(12. * factor))
                                .line_height(px(16. * factor))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(p.secondary)
                                .when(more && selected, |d| d.opacity(0.))
                                .when(more && !selected, |d| d.group_hover("canvas-card", |d| d.opacity(0.)))
                                .child(note),
                        )
                        .when(more, |d| d.child(div().absolute().right_0().top(px(-4.)).child(self.header_more(id, selected, p, cx)))),
                ),
                None => d.when(more, |d| d.child(self.header_more(id, selected, p, cx))),
            })
    }
}
