//! 画布当前结果的文件信息、生成参数和参考素材

use super::super::{
    layout::{HEAD, Rect, media, output},
    surface,
};
use super::*;
use crate::pages::widgets::{cover, date_medium};
use crate::store::assets::thumb;
use crate::ui::{number, popup, tooltip};
use shotpoet_core::api::canvas::new_key;

#[derive(Default)]
pub(super) struct Info {
    target: BoundsCell,
    opened: Option<Selection>,
    sizes: HashMap<String, u64>,
}

struct Selection {
    node: String,
    version: String,
    output: String,
    expanded: bool,
}

impl Selection {
    fn matches(&self, node: &Value) -> bool {
        node["key"] == self.node && version_key(node) == self.version && output(node)["id"] == self.output
    }
}

fn file(out: &Value) -> &str {
    ["video", "file", "image"].iter().map(|&field| string(&out[field])).find(|path| !path.is_empty()).unwrap_or_default()
}

fn refunded(out: &Value) -> i64 {
    out["refundedCredits"].as_i64().unwrap_or_default().max(0)
}

// 生成记录的积分是实扣，单项产物的积分是退还前的扣除额
pub(super) fn generation_credits(record: &Value) -> Option<(i64, i64)> {
    let charged = record["credits"].as_i64().filter(|n| *n >= 0)?;
    let refund = array(&record["outputs"]).iter().map(refunded).fold(0, i64::saturating_add);
    Some((charged, refund))
}

fn result_credits(record: &Value, out: &Value) -> Option<(i64, i64)> {
    let edit = &record["videoEdit"];
    let shared = !array(&edit["segments"]).is_empty() || edit["operation"] == "erase";
    let Some(amount) = out["credits"].as_i64().filter(|n| *n >= 0) else {
        return generation_credits(record);
    };
    if record["kind"] == "audio" || (shared && amount == 0) {
        return generation_credits(record);
    }
    let refund = refunded(out);
    Some(((amount - refund).max(0), refund))
}

fn file_type(path: &str, kind: &str) -> String {
    let ext = path.split(['?', '#']).next().unwrap_or_default().rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "JPEG".into(),
        "webp" => "WebP".into(),
        "webm" => "WebM".into(),
        "png" | "gif" | "avif" | "mp4" | "mov" | "mp3" | "wav" | "ogg" | "flac" | "m4a" => ext.to_ascii_uppercase(),
        _ => t(&format!("common.{kind}")),
    }
}

fn bytes(size: u64) -> String {
    let (unit, value) = if size >= 1_048_576 {
        ("detail.bytes.mb", number::decimal(size as f64 / 1_048_576., 1))
    } else if size >= 1024 {
        ("detail.bytes.kb", number::integer(((size + 512) / 1024) as i64))
    } else {
        ("detail.bytes.b", number::integer(size as i64))
    };
    t_with(unit, &[("value", value)])
}

fn created(value: &Value) -> String {
    chrono::DateTime::parse_from_rfc3339(string(value))
        .ok()
        .map(|time| time.to_utc())
        .or_else(|| value.as_i64().and_then(chrono::DateTime::from_timestamp_millis))
        .map(|time| {
            let local = time.with_timezone(&chrono::Local);
            let pattern = if language() == crate::i18n::Language::En { "%-I:%M %p" } else { "%H:%M" };
            format!("{} {}", date_medium(&local.to_rfc3339()), local.format(pattern))
        })
        .unwrap_or_default()
}

pub(super) fn timecode(seconds: f64, fraction: bool) -> String {
    let value = if fraction { (seconds * 10.).round() as u64 } else { seconds.round() as u64 * 10 };
    let base = format!("{:02}:{:02}", value / 600, value / 10 % 60);
    if fraction { format!("{base}.{}", value % 10) } else { base }
}

// 视频编辑结果的说明：擦除物体注明替换的范围，续写列出时间点，没有接上原片时注明，只改部分时段的列出各段
fn segment_rows(record: &Value, out: &Value) -> Vec<(&'static str, String)> {
    let edit = &record["videoEdit"];
    // 结果标识以序号结尾，第一项是接回原片的
    let index = string(&out["id"]).rsplit_once('_').and_then(|(_, number)| number.parse::<usize>().ok()).unwrap_or(1).saturating_sub(1);
    if edit["operation"] == "erase" {
        let key = if index == 0 { "canvasInfo.composited" } else { "canvasInfo.regenerated" };
        return vec![("canvasInfo.result", t(key))];
    }
    let mut rows = vec![];
    if let Some(at) = edit["at"].as_f64().filter(|at| *at > 0.) {
        rows.push(("canvasInfo.extendedAt", timecode(at, true)));
    }
    if edit["detached"] == true {
        rows.push(("canvasInfo.result", t("canvasInfo.detached")));
    }
    if rows.is_empty() {
        rows.extend(ranges_row(edit, index));
    }
    rows
}

fn ranges_row(edit: &Value, index: usize) -> Option<(&'static str, String)> {
    let segments = array(&edit["segments"]);
    let mut ranges = vec![];
    for (i, item) in segments.iter().enumerate() {
        if index != 0 && i + 1 != index {
            continue;
        }
        let range = format!("{} – {}", timecode(item["start"].as_f64()?, true), timecode(item["end"].as_f64()?, true));
        ranges.push(match (index, string(&item["state"])) {
            (0, "failed") => t_with("canvasInfo.failed", &[("range", range)]),
            (0, state) if !matches!(state, "" | "joined") => t_with("canvasInfo.length", &[("range", range)]),
            _ => range,
        });
    }
    (!ranges.is_empty()).then(|| (if index == 0 { "canvasInfo.edited" } else { "canvasInfo.segment" }, ranges.join("\n")))
}

fn quality(record: &Value) -> String {
    let mut items = Vec::new();
    if let Some(resolution) = record["resolution"].as_str().filter(|s| !s.is_empty()) {
        items.push(resolution.to_owned());
    }
    match string(&record["quality"]) {
        "" => {}
        q @ ("max" | "xhigh" | "high" | "medium" | "low") => items.push(t(&format!("composer.quality.{q}"))),
        q => items.push(q.to_owned()),
    }
    if record["draft"] == true {
        items.push(t("create.draft"));
    }
    if record["transparent"] == true {
        items.push(t("composer.background.transparent"));
    }
    items.join(" · ")
}

fn valid_file(path: &str, guest: bool) -> bool {
    path.starts_with(if guest { "/api/canvas/shared/" } else { "/api/files/" })
        && !path.contains(['\\', '%', '#'])
        && !path.split('/').any(|part| matches!(part, "." | ".."))
}

struct Reference {
    source: String,
    image: Option<String>,
    kind: &'static str,
    label: String,
}

fn references(record: &Value, guest: bool) -> Vec<Reference> {
    let mut items = vec![];
    for (i, path) in array(&record["refs"]).iter().enumerate() {
        let path = string(path);
        items.push(Reference {
            source: path.to_owned(),
            image: valid_file(path, guest).then(|| thumb(path, 320)),
            kind: "image",
            label: t_with("composer.mention.image", &[("index", (i + 1).to_string())]),
        });
    }
    if let Some(path) = record["endFrame"].as_str().filter(|s| !s.is_empty()) {
        items.push(Reference {
            source: path.to_owned(),
            image: valid_file(path, guest).then(|| thumb(path, 320)),
            kind: "image",
            label: t("canvas.edges.end"),
        });
    }
    for (field, kind, key) in [("videos", "video", "composer.mention.video"), ("audios", "audio", "composer.referenceAudio")] {
        for (i, path) in array(&record[field]).iter().enumerate() {
            items.push(Reference {
                source: string(path).to_owned(),
                image: None,
                kind,
                label: t_with(key, &[("index", (i + 1).to_string())]),
            });
        }
    }
    items
}

impl Canvas {
    pub(in crate::canvas) fn dismiss_node_info(&mut self, cx: &mut Context<Self>) -> bool {
        if self.inspector.info.opened.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    pub(in crate::canvas) fn info_anchor(&self) -> BoundsCell {
        self.inspector.info.target.clone()
    }

    pub(in crate::canvas) fn show_node_info(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.selected.first().and_then(|key| self.node(key)) else { return };
        if self.denied || self.selected.len() != 1 {
            return;
        }
        let out = output(node);
        let path = file(out).to_owned();
        let opened = Selection {
            node: string(&node["key"]).to_owned(),
            version: version_key(node).to_owned(),
            output: string(&out["id"]).to_owned(),
            expanded: false,
        };
        let paths = references(&node["generation"], self.guest).into_iter().filter_map(|item| item.image).collect();
        self.inspector.info.opened = Some(opened);
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
        cx.notify();
        self.fetch_info_size(path, cx);
    }

    pub(in crate::canvas) fn fetch_info_size(&self, path: String, cx: &mut Context<Self>) {
        if !valid_file(&path, self.guest) || self.inspector.info.sizes.contains_key(&path) {
            return;
        }
        // 只取原文件长度，预览图和存储配额不代表原文件大小
        let client = self.client(cx);
        let Ok(request) = client.request(Method::HEAD, &path) else { return };
        let board = self.board.clone();
        let epoch = self.access_epoch;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let response = client.send(request.timeout(Duration::from_secs(10))).await.ok()?.error_for_status().ok()?;
                response.headers().get(reqwest::header::CONTENT_LENGTH)?.to_str().ok()?.parse::<u64>().ok().filter(|size| *size > 0)
            })
            .await;
            if let Ok(Some(size)) = result {
                let _ = this.update(cx, |this, cx| {
                    if !this.denied && this.access_epoch == epoch && this.board == board {
                        this.inspector.info.sizes.insert(path, size);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn view_reference(&mut self, index: usize, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.denied || self.viewer.is_some() || !valid_file(path, self.guest) {
            return;
        }
        let Some(node) = self.selected.first().and_then(|key| self.node(key)) else { return };
        if !self.inspector.info.opened.as_ref().is_some_and(|opened| opened.matches(node)) {
            return;
        }
        let refs = references(&node["generation"], self.guest);
        if refs.get(index).is_none_or(|item| item.source != path) {
            return;
        }
        let items = refs.into_iter().map(|item| (item.source, item.label, item.kind)).collect();
        self.focus.focus(window, cx);
        self.preview_references(string(&node["key"]).to_owned(), items, index, cx);
    }

    fn reuse_node_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.denied || self.busy || self.selected.len() != 1 {
            return;
        }
        let Some(node) = self.node(&self.selected[0]) else { return };
        if node["kind"] != "generation"
            || tool(node)
            || self.in_run(&self.selected[0])
            || !self.inspector.info.opened.as_ref().is_some_and(|opened| opened.matches(node))
        {
            return;
        }
        // 复用已生成版本，不带入参数编辑器里未提交的修改或人物授权
        let (mut draft, inputs) = copied_draft("generation", &fields(node));
        let links = array(&inputs);
        let record = &node["generation"];
        let mut from = links.to_vec();
        for (key, roles) in [("refs", &["ref", "start"][..]), ("videos", &["video"][..]), ("audios", &["audio"][..])] {
            let same_count = array(&record[key]).len() == links.iter().filter(|item| roles.contains(&string(&item["role"]))).count();
            if !same_count {
                from.retain(|item| !roles.contains(&string(&item["role"])));
            }
        }
        prompt::remap(&mut draft["prompt"], &from, links);
        let key = new_key();
        let order = node["order"].as_i64().unwrap_or_default().saturating_add(1);
        let mut body = json!({"key":key,"kind":"draft","draft":draft,"inputs":inputs,"order":order});
        let was_model = body["draft"]["model"].clone();
        self.normalize_draft(&mut body, cx);
        if was_model != body["draft"]["model"] {
            toast::show(cx, t("canvas.batch.modelReplaced"), false);
        }
        self.anchor = self.boxes.get(&self.selected[0]).map(|current| {
            let rect = Rect::from_node(&body);
            self.screen(current.x + rect.w / 2., current.y + current.h + HEAD + 96. + rect.h / 2.)
        });
        self.dismiss_node_info(cx);
        self.focus.focus(window, cx);
        self.inspector.focus_new = Some(key);
        self.place(body, cx);
    }

    pub(in crate::canvas) fn info_model(&self, record: &Value, cx: &App) -> String {
        let id = string(&record["model"]);
        if let Some(model) = self.inspector.audio.iter().chain(self.inspector.video.iter()).flatten().find(|m| m["id"] == id)
            && let Some(name) = model["name"].as_str().filter(|name| !name.is_empty())
        {
            return name.to_owned();
        }
        self.store.read(cx).acct.models.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| id.to_owned())
    }

    pub(in crate::canvas) fn credit_summary(charged: i64, refunded: i64) -> String {
        let mut line = t_with("canvas.chat.run.credits", &[("charged", number::integer(charged))]);
        if refunded > 0 {
            line.push_str(" · ");
            line.push_str(&t_with("canvas.chat.run.refunded", &[("refunded", number::integer(refunded))]));
        }
        line
    }

    pub(in crate::canvas) fn info_table(&self, node: &Value, out: &Value, author: Option<&str>, cx: &App) -> Div {
        let p = cx.theme();
        let author = author.or_else(|| self.inspector.authors.get(string(&node["generation"]["key"])).and_then(Option::as_deref));
        let upload = node["kind"] == "asset";
        let record = if upload { &node["upload"] } else { &node["generation"] };
        let kind = media(node);
        let mut rows = vec![("common.type", file_type(file(out), kind))];
        if !upload {
            rows.push(("common.model", self.info_model(record, cx)));
            if self.owner() {
                rows.push(("detail.agentProject", string(&record["agent"]["name"]).to_owned()));
                rows.push(("canvas.history.author", author.unwrap_or_default().to_owned()));
            }
            if kind == "audio" {
                let op = record["audio"]["operation"].as_str().unwrap_or("speech");
                rows.push(("canvasInspector.audioUse", t(&format!("canvasInspector.audioTools.{op}"))));
            } else {
                if let Some(op) = record["videoEdit"]["operation"].as_str() {
                    rows.push(("canvasInspector.audioUse", t(&format!("canvasInspector.videoEditTools.{op}"))));
                    rows.extend(segment_rows(record, out));
                }
                rows.push(("common.quality", quality(record)));
                let ratio = string(&record["ratio"]);
                rows.push(("common.ratio", if ratio == "auto" { t("common.ratioAuto") } else { ratio.to_owned() }));
            }
        }
        if matches!(kind, "video" | "audio")
            && let Some(seconds) =
                [&out["seconds"], &out["duration"], &record["duration"]].into_iter().filter_map(Value::as_f64).find(|n| *n > 0.)
        {
            rows.push(("common.duration", timecode(seconds, false)));
        }
        if let (Some(width), Some(height)) = (out["width"].as_u64(), out["height"].as_u64())
            && width > 0
            && height > 0
        {
            rows.push(("common.dimensions", format!("{width} × {height}")));
        }
        if let Some(size) = self.inspector.info.sizes.get(file(out)) {
            rows.push(("common.size", bytes(*size)));
        }
        rows.push((if upload { "library.preview.uploaded" } else { "common.created" }, created(&record["createdAt"])));
        if self.owner()
            && !upload
            && let Some((charged, refunded)) = result_credits(record, out)
        {
            let amount = if refunded > 0 { Self::credit_summary(charged, refunded) } else { format!("-{}", number::integer(charged)) };
            rows.push(("common.credits", amount));
        }
        rows.retain(|(_, value)| !value.is_empty());
        div().flex_none().v_flex().children(rows.into_iter().enumerate().map(|(i, (key, value))| {
            div()
                .flex_none()
                .min_h(px(32.))
                .h_flex()
                .items_center()
                .gap(px(12.))
                .py(px(6.))
                .t_caption()
                .when(i > 0, |row| row.border_t_1().border_color(p.border))
                .child(div().flex_none().text_color(p.tertiary).child(t(key)))
                .child(div().flex_1().min_w_0().h_flex().justify_end().child(div().min_w_0().child(value)))
        }))
    }

    fn info_body(&self, node: &Value, author: Option<&str>, expanded: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let out = output(node);
        let record = &node["generation"];
        let title = crate::canvas::edit::display_name(out).unwrap_or_else(|| string(&out["id"]));
        let viewport = window.viewport_size();
        let mut body = div()
            .id("node-info-body")
            .w(px(360f32.min(f32::from(viewport.width) - 32.)))
            .max_h(px((f32::from(viewport.height) - 136.).max(160.)))
            .overflow_y_scroll()
            .v_flex()
            .gap(px(14.))
            .p(px(16.))
            .bg(p.surface)
            .rounded(px(16.))
            .shadow(p.popover())
            .text_color(p.primary)
            .child(div().flex_none().t_body_strong().truncate().child(title.to_owned()));
        let text = prompt::content(&record["prompt"]).text().to_string();
        let refs = references(record, self.guest);
        if !text.is_empty() || !refs.is_empty() {
            let mut prompt = div().flex_none().v_flex().gap(px(10.)).rounded(px(12.)).bg(p.background).p(px(12.));
            let long = text
                .lines()
                .map(|line| line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum::<usize>().max(1).div_ceil(38))
                .sum::<usize>()
                > 3;
            if !text.is_empty() {
                prompt = prompt.child(div().flex_none().t_body().when(long && !expanded, |v| v.line_clamp(3)).child(text));
            }
            if !refs.is_empty() {
                let images = &self.store.read(cx).images;
                prompt = prompt.child(div().flex_none().h_flex().flex_wrap().gap(px(6.)).children(refs.into_iter().enumerate().map(
                    |(index, item)| {
                        let glyph = match item.kind {
                            "image" => "type-image",
                            "video" => "type-video",
                            _ => "music",
                        };
                        let image = item.image.as_deref().and_then(|path| {
                            [path, &item.source].into_iter().find(|p| matches!(images.get(p), Some(crate::images::Thumb::Ready(_))))
                        });
                        let path = item.source.clone();
                        let tile = div()
                            .id(("node-info-reference", index))
                            .flex_none()
                            .size(px(40.))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(p.surface)
                            .h_flex()
                            .justify_center()
                            .items_center()
                            .when(valid_file(&path, self.guest), |tile| {
                                tile.cursor_pointer()
                                    .hover(|v| v.opacity(0.8))
                                    .on_click(cx.listener(move |this, _, window, cx| this.view_reference(index, &path, window, cx)))
                            })
                            .tooltip(tooltip::text(item.label));
                        if let Some(path) = image {
                            tile.child(cover(images, Some(path)))
                        } else {
                            tile.child(icon(glyph, 18, p.secondary))
                        }
                    },
                )));
            }
            let reuse = !self.read_only && node["kind"] == "generation" && !tool(node);
            if long || reuse {
                let mut actions = div().h_flex().items_center().gap(px(8.));
                if long {
                    actions = actions.child(
                        button::outline("node-info-expand", t(if expanded { "detail.collapse" } else { "detail.expand" }))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(opened) = &mut this.inspector.info.opened {
                                    opened.expanded = !opened.expanded;
                                    cx.notify();
                                }
                            })),
                    );
                }
                if reuse {
                    actions = actions.child(div().flex_1()).child(
                        button::outline("node-info-reuse", t("canvas.menu.duplicate"))
                            .icon("reuse")
                            .small()
                            .disabled(self.busy || self.in_run(string(&node["key"])))
                            .on_click(cx.listener(|this, _, window, cx| this.reuse_node_info(window, cx))),
                    );
                }
                prompt = prompt.child(actions);
            }
            body = body.child(prompt);
        }
        body.child(self.info_table(node, out, author, cx)).into_any_element()
    }

    pub(super) fn node_info(
        &mut self,
        node: &Value,
        author: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let out = output(node);
        let ready = matches!(string(&node["kind"]), "asset" | "generation")
            && out["deletedAt"].is_null()
            && out["pending"] != true
            && !string(&out["id"]).is_empty()
            && (out["status"] == "succeeded" || (node["kind"] == "asset" && !file(out).is_empty()));
        if !ready || self.inspector.info.opened.as_ref().is_some_and(|opened| !opened.matches(node)) {
            self.inspector.info.opened = None;
        }
        if !ready {
            return None;
        }
        let info = &self.inspector.info;
        let arranged = crate::canvas::media::Asset::selected(self).is_some();
        if arranged && info.opened.is_none() {
            return None;
        }
        let mut button = div().relative().when(!arranged, |d| {
            d.child(
                surface::tool("canvas-node-info", "info", "common.info", info.opened.is_some(), cx.theme())
                    .relative()
                    .child(info.target.track())
                    .on_click(cx.listener(|this, _, _, cx| this.show_node_info(cx))),
            )
        });
        if let Some(opened) = &info.opened {
            let content = self.info_body(node, author, opened.expanded, window, cx);
            let target = cx.weak_entity();
            let popup = popup::popup(window, cx, info.target.get(), Place::new(Side::Below, Align::End, 8.), content, move |window, cx| {
                let _ = target.update(cx, |this, cx| {
                    this.dismiss_node_info(cx);
                    this.focus.focus(window, cx);
                });
            });
            if arranged {
                return Some(popup);
            }
            button = button.child(popup);
        }
        Some(button.into_any_element())
    }
}
