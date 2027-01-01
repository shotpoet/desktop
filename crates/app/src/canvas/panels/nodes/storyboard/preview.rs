//! 素材视图右侧的就地预览。画面、播放与分类都在这里，编辑沿用检查器

use super::*;

const PAD: f32 = 16.;
const CLASSES: [&[(&str, &str)]; 2] = [
    &[("character", "canvas.mention.character"), ("scene", "canvas.mention.scene"), ("prop", "canvas.mention.prop")],
    &[("clip", "canvas.board.clip"), ("film", "canvas.board.film")],
];

pub(super) fn classes(kind: usize) -> &'static [(&'static str, &'static str)] {
    if matches!(kind, 1 | 2) { CLASSES[kind - 1] } else { &[] }
}

impl Canvas {
    /// 视频没有标注时，剪辑方案与它导出的视频归为成片，其余归为片段
    pub(super) fn class<'a>(&self, node: &'a Value) -> &'a str {
        let marked = node["category"].as_str().unwrap_or_default();
        let kind = category(node);
        if classes(kind).iter().any(|(class, _)| *class == marked) {
            return marked;
        }
        if kind != 2 {
            return "";
        }
        let exported = || {
            node["kind"] == "asset"
                && array(&node["inputs"])
                    .iter()
                    .filter_map(|input| self.node(input["node"].as_str()?))
                    .any(|source| source["cut"].is_object())
        };
        if node["cut"].is_object() || exported() { "film" } else { "clip" }
    }

    /// 预览的素材。选中多个或没有选中时不显示预览
    pub(super) fn board_subject(&self) -> Option<&Value> {
        if self.inspector_width() <= 0. {
            return None;
        }
        self.node(&self.selected[0])
    }

    /// 素材区与预览区的宽度
    pub(super) fn board_widths(&self, zones: &Zones) -> XY {
        let total = (self.size.0 - self.inspector_width()).max(1.);
        if self.board_subject().is_none() {
            return (total, 0.);
        }
        let preview = (total * zones.preview).clamp(280_f32.min(total / 2.), (total - 260.).max(total / 2.));
        (total - preview, preview)
    }

    /// 预览画面的尺寸，播放组件按它排布按钮
    pub(in crate::canvas) fn board_size(&self, id: &str) -> Option<XY> {
        let board = self.manage.list.board.as_ref()?;
        let node = self.board_subject().filter(|node| key(node) == id)?;
        let kind = category(node);
        let chips = if classes(kind).is_empty() || !self.classifiable() { 0. } else { 44. };
        let area =
            ((self.board_widths(&board.zones).1 - PAD * 2.).max(1.), (self.size.1 - TITLE - zones::HEADER - PAD * 2. - chips).max(1.));
        if kind == 3 {
            return Some((area.0, area.1.min(160.)));
        }
        let r = self.boxes.get(id)?;
        let ratio = (r.w / r.h.max(1.)).clamp(0.05, 20.);
        Some(if area.0 / area.1 > ratio { (area.1 * ratio, area.1) } else { (area.0, area.0 / ratio) })
    }

    fn classifiable(&self) -> bool {
        self.owner() && self.realtime()
    }

    fn classify(&mut self, id: &str, class: &str, cx: &mut Context<Self>) {
        let Some(node) = self.node(id) else { return };
        let old = node["category"].as_str().unwrap_or_default();
        let next = if self.class(node) == class && old == class { "" } else { class };
        if next != old {
            self.change(json!({"nodes":[{"key":id,"category":next,"expectCategory":old}]}), cx);
        }
    }

    pub(super) fn board_preview(&self, width: f32, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let node = self.board_subject()?;
        let id = key(node).to_owned();
        let kind = category(node);
        let title = edit::title(node);
        let header = div()
            .h_flex()
            .flex_none()
            .h(px(zones::HEADER))
            .items_center()
            .gap(px(4.))
            .pl(px(PAD))
            .pr(px(8.))
            .child(div().flex_1().min_w_0().truncate().t_body_strong().child(title))
            .child(tool("storyboard-locate", "zoom-focus", "canvas.cut.showNode", false, p).on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| this.reveal(id.clone(), window, cx)
            })))
            .child(tool("storyboard-deselect", "close", "common.close", false, p).on_click(cx.listener(|this, _, window, cx| {
                this.select(vec![], cx);
                this.focus.focus(window, cx);
            })));
        let waiting = matches!(output(node)["status"].as_str(), Some("pending" | "running" | "queued"));
        let content = if kind == 4 || node["kind"] == "draft" {
            let text = if node["kind"] == "draft" { words(node) } else { layout::prompt(node) };
            let empty = text.trim().is_empty();
            div()
                .id(SharedString::from(format!("storyboard-text-{id}")))
                .size_full()
                .overflow_y_scroll()
                .px(px(PAD))
                .pb(px(PAD))
                .t_body()
                .text_color(if empty { p.tertiary } else { p.primary })
                .child(if empty { t(if node["kind"] == "draft" { "canvas.labels.draft" } else { "canvas.labels.text" }) } else { text })
                .into_any_element()
        } else {
            let size = self.board_size(&id)?;
            let face = div()
                .relative()
                .w(px(size.0))
                .h(px(size.1))
                .rounded(px(self.card_radius(size)))
                .overflow_hidden()
                .bg(p.surface_hover)
                .child(self.media_face(node, size, p, cx))
                .when(!waiting, |d| d.children(self.node_playback(node, size, true, p, cx)))
                .when(kind == 1 && !waiting && preview(node).is_some(), |d| {
                    let id = id.clone();
                    d.child(div().id("storyboard-enlarge").absolute().inset_0().cursor_pointer().on_click(cx.listener(
                        move |this, event: &ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                this.preview_results(&id, cx);
                            }
                        },
                    )))
                });
            div().size_full().flex().items_center().justify_center().p(px(PAD)).child(face).into_any_element()
        };
        let current = self.class(node);
        let chips = (!classes(kind).is_empty() && self.classifiable()).then(|| {
            div().h_flex().flex_none().h(px(44.)).items_center().justify_center().gap(px(6.)).children(classes(kind).iter().map(
                |&(class, label)| {
                    let id = id.clone();
                    chip(SharedString::from(format!("storyboard-class-{class}")), t(label), current == class, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.classify(&id, class, cx)))
                },
            ))
        });
        Some(
            div()
                .w(px(width))
                .h_full()
                .flex_none()
                .v_flex()
                .border_l_1()
                .border_color(p.border)
                .child(header)
                .child(div().flex_1().min_h_0().child(content))
                .children(chips)
                .into_any_element(),
        )
    }
}
