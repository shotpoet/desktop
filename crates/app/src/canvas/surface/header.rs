//! 标题行按屏幕宽度分配名称、编组标签和当前结果的规格

use super::*;

pub(in crate::canvas) fn node_icon(node: &Value) -> &'static str {
    match media(node) {
        "text" => "text-node",
        "script" => "format-ordered",
        "tool" if node["cut"].is_object() => "agent-editing",
        "tool" => "director",
        "video" => "type-video",
        "audio" => "sound",
        _ => "type-image",
    }
}

fn specs(node: &Value, record: &Value) -> String {
    let out = output(node);
    let duration = |seconds: f64| t_with("composer.seconds", &[("seconds", seconds.round().max(1.).to_string())]);
    let mut parts = Vec::new();
    if let Some(cut) = node.get("cut").filter(|v| v.is_object()) {
        if let Some(ratio) = cut["ratio"].as_str() {
            parts.push(ratio.to_owned());
        }
        if let Some(clips) = cut["clips"].as_u64() {
            parts.push(t_with("canvas.cut.clips", &[("count", clips.to_string())]));
        }
        if let Some(seconds) = layout::output_seconds(cut) {
            parts.push(crate::stages::storyboard::logic::clock(seconds));
        }
    } else if node["kind"] == "asset" {
        if let (Some(w), Some(h)) = (out["width"].as_u64(), out["height"].as_u64())
            && w > 0
            && h > 0
            && media(node) != "audio"
        {
            parts.push(format!("{w} × {h}"));
        }
    } else if node["kind"] == "draft" {
        if record["kind"] == "audio" {
            let audio = &record["audio"];
            let op = audio["operation"].as_str().unwrap_or("speech");
            parts.push(edit::translated("canvasInspector.audioTools", op, "common.audio"));
            if let Some(seconds) = layout::output_seconds(audio) {
                parts.push(duration(seconds));
            }
        } else if let Some(op) = record["videoEdit"]["operation"].as_str() {
            parts.push(edit::translated("canvasInspector.videoEditTools", op, "common.video"));
            if let Some(tier) = record["videoEdit"]["tier"].as_str().filter(|s| !s.is_empty()) {
                parts.push(match tier {
                    "standard" | "pro" => t(&format!("canvas.videoEdit.tiers.{tier}")),
                    _ => tier.to_owned(),
                });
            }
            if let Some(added) = record["videoEdit"]["added"].as_f64().filter(|s| *s > 0.) {
                parts.push(format!("+{}", duration(added)));
            }
        } else if let Some(ratio) = record["ratio"].as_str() {
            parts.push(if ratio == "auto" { t("common.ratioAuto") } else { ratio.to_owned() });
        }
    } else if node["kind"] == "generation" {
        if record["kind"] != "audio" {
            if let Some(resolution) = record["resolution"].as_str().filter(|s| !s.is_empty()) {
                parts.push(resolution.to_owned());
            }
            if let Some(quality) = record["quality"].as_str().filter(|s| !s.is_empty()) {
                parts.push(inspector::quality_label(quality));
            }
        }
        if let Some(seconds) = layout::output_seconds(out).or_else(|| layout::output_seconds(record)) {
            parts.push(duration(seconds));
        }
    }
    parts.join(" · ")
}

impl Canvas {
    /// 绘制、连线避让和指针命中共用标题高度
    pub(in crate::canvas) fn header_height(&self, node: &Value, r: Rect) -> f32 {
        if self.renaming_node(node) {
            return HEAD;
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

    pub(super) fn node_header(&self, node: &Value, groups: &[&Value], w: f32, head: f32, p: Palette, cx: &Context<Self>) -> Div {
        let generation = node["kind"] == "generation";
        let record = if generation { &node["generation"] } else { self.card_draft(node) };
        let versions = array(&node["versions"]).len();
        let editing = self.renaming_node(node);
        let split = self.auto && generation && !self.read_only && !editing;
        let min_width = if split {
            320.
        } else if generation {
            260.
        } else {
            180.
        };
        let factor = head / HEAD;
        let side = (16. * factor).round();
        let details = !editing && w >= min_width;
        let room = if split || details { w * 0.5 - 20. } else { w - 4. };
        let glyph = node_icon(node);
        let store = self.store.read(cx);
        let logo = record["model"]
            .as_str()
            .and_then(|id| store.model(id))
            .and_then(|model| model.icon.as_ref())
            .filter(|info| !info.url.is_empty() && room >= 94.)
            .and_then(|info| store.image(&ui::model_icon::cache_key(&info.url, info.mono, p.dark)));
        let show_kind = logo.is_none() || glyph != "type-image";
        let show_version = !editing && factor == 1. && versions > 1 && room >= 110.;
        let tags_room = room - 80. - if show_version { 36. } else { 0. } - if logo.is_some() && show_kind { 22. } else { 0. };
        let left = div()
            .h_flex()
            .items_center()
            .min_w_0()
            .gap(px(6. * factor))
            .when(split, |d| d.max_w(px(room)))
            .when_some(logo, |d, image| d.child(img(image).size(px(side)).flex_none().object_fit(ObjectFit::Contain)))
            .when(show_kind, |d| d.child(icon(glyph, side as u32, p.tertiary)))
            .child(self.node_name(node, if split { room } else { w }, p, cx))
            .when(!editing && factor == 1. && !groups.is_empty() && tags_room >= 24., |d| {
                d.child(self.group_tags(groups, tags_room, p, cx))
            })
            .when(show_version, |d| d.child(div().flex_none().t_caption().text_color(p.tertiary).child(format!("×{versions}"))));
        let mut header = div()
            .absolute()
            .top(px(-head))
            .w_full()
            .h(px(head))
            .px(px(2.))
            .h_flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .t_caption_strong()
            .when(factor < 1., |d| d.text_size(px(12. * factor)).line_height(px(side)).opacity(((self.scale - 0.14) / 0.06).clamp(0., 1.)))
            .text_color(p.primary)
            .child(left);
        if details {
            let specs = specs(node, record);
            let credits = node["generation"]["credits"].as_i64().filter(|v| self.owner() && *v > 0);
            let model = if w >= 420. && record["model"].is_string() { self.info_model(record, cx) } else { String::new() };
            let dot = || div().flex_none().text_color(p.disabled).child("·");
            let right = div()
                .h_flex()
                .flex_none()
                .max_w(px(room))
                .items_center()
                .gap(px(4.))
                .t_caption()
                .text_color(p.tertiary)
                .when(!model.is_empty(), |d| {
                    d.child(div().min_w_0().truncate().child(model)).when(!specs.is_empty() || credits.is_some(), |d| d.child(dot()))
                })
                .when(!specs.is_empty(), |d| d.child(div().min_w_0().truncate().child(specs)).when(credits.is_some(), |d| d.child(dot())))
                .when_some(credits, |d, amount| {
                    d.child(
                        div()
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(2.))
                            .child(icon("credit", 12, p.tertiary))
                            .child(ui::compact_credits(amount)),
                    )
                });
            header = header.child(right);
        }
        header
    }
}
