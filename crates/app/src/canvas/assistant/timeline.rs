//! 画布对话中的操作、引用与节点定位

use super::super::{HEAD, Rect, edit, media, preview};
use super::*;

mod files;
mod steps;
pub(super) use files::ChatFiles;
pub(super) use steps::{Log, rows};

#[derive(Clone)]
pub(super) enum Target {
    Node(String),
    Output(String),
    Frame(String),
    Cut(String),
}

pub(super) fn targets(content: &Value) -> Vec<Target> {
    let items = array(&content["targets"]);
    let items = if items.is_empty() { std::slice::from_ref(&content["target"]) } else { items };
    items
        .iter()
        .filter_map(|item| {
            let key = item["key"].as_str()?.to_owned();
            match item["kind"].as_str() {
                Some("frame") => Some(Target::Frame(key)),
                Some("cut") => Some(Target::Cut(key)),
                Some("node") | None => Some(Target::Node(key)),
                _ => None,
            }
        })
        .collect()
}

fn operation(text: &str) -> String {
    if text == "Inserted a template" {
        return t("canvasAgent.operations.insertedTemplate");
    }
    let translate = |part: &str| {
        let mut parts = part.split_whitespace();
        let verb = parts.next()?;
        let count = parts.next()?.parse::<usize>().ok()?;
        let kind = parts.next()?.trim_end_matches('s');
        if parts.next().is_some() {
            return None;
        }
        let key = match (verb, kind) {
            ("Added", "draft") => "addedDrafts",
            ("Updated", "draft") => "updatedDrafts",
            ("Removed", "draft") => "removedDrafts",
            ("Added", "text") => "addedTexts",
            ("Updated", "text") => "updatedTexts",
            ("Added", "script") => "addedScripts",
            ("Updated", "script") => "updatedScripts",
            ("Added", "frame") => "addedFrames",
            ("Updated", "frame") => "updatedFrames",
            ("Added", "cut") => "addedCuts",
            ("Updated", "cut") => "updatedCuts",
            _ => return None,
        };
        Some(t_with(&format!("canvasAgent.operations.{key}"), &[("count", count.to_string())]))
    };
    let parts = text.split(", ").map(translate).collect::<Option<Vec<_>>>();
    parts.map_or_else(|| operation_text(text), |v| v.join(&t("agent.operations.separator")))
}

impl Canvas {
    fn focus_targets(&mut self, targets: &[Target], cx: &mut Context<Self>) -> bool {
        let mut selected = Vec::new();
        let mut frame = None;
        for target in targets {
            match target {
                Target::Node(id) | Target::Output(id) if self.boxes.contains_key(id) && !selected.contains(id) => selected.push(id.clone()),
                Target::Frame(id) => {
                    if let Some(rect) = self.frame_boxes.get(id).copied() {
                        frame = Some(frame.map_or(rect, |other: Rect| other.union(rect)));
                    }
                }
                _ => {}
            }
        }
        if selected.is_empty() && frame.is_none() {
            return false;
        }
        self.select(selected, cx);
        // 选中单个节点时，右侧检查器会压缩助手的可用宽度
        let bounds = self.bounds.get();
        if bounds.origin.x > px(0.) {
            let width = f32::from(bounds.origin.x + bounds.size.width);
            self.size.0 = width - self.assistant.layout.width(width, self.inspector_width());
        }
        if let Some(frame) = frame {
            let r = self.extent(true).map_or(frame, |rect| rect.union(frame));
            let center = self.center();
            let (w, h) = self.visible_size();
            self.scale = ((w - 164.).max(120.) / r.w).min((h - 166.).max(120.) / (r.h + HEAD)).clamp(0.05, 1.);
            self.camera = (center.0 - (r.x + r.w / 2.) * self.scale, center.1 - (r.y + r.h / 2.) * self.scale);
        } else {
            self.fit(true);
        }
        self.viewport_changed(cx);
        if let [Target::Output(id)] = targets {
            self.play_agent_video(id, cx);
        }
        true
    }

    pub(super) fn locate_targets(&mut self, targets: Vec<Target>, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || !self.chat_open || self.closing {
            return;
        }
        self.assistant.locate = None;
        if let [Target::Cut(id)] = targets.as_slice() {
            self.request_cut(id.clone(), cx);
            return;
        }
        if !self.focus_targets(&targets, cx) {
            self.assistant.locate = Some((targets, self.selected.clone(), self.camera));
            self.refresh(cx);
        }
    }

    pub(super) fn finish_locate(&mut self, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || !self.chat_open || self.closing || self.assistant.menu {
            self.assistant.locate = None;
            return;
        }
        if self.loading || self.busy || self.refresh_pending || self.drag.is_some() {
            return;
        }
        let Some((targets, selection, camera)) = self.assistant.locate.take() else { return };
        if selection == self.selected && camera == self.camera && !self.focus_targets(&targets, cx) {
            toast::error(cx, t(if self.failed { "canvas.chat.syncFailed" } else { "canvas.chat.nodesGone" }));
        }
    }

    pub(super) fn assistant_node_name(&self, id: &str) -> String {
        let Some(node) = self.node(id) else { return t("agent.chat.missing") };
        let name = edit::custom_title(node).map(str::to_owned).unwrap_or_else(|| prompt(node));
        if name.trim().is_empty() { edit::title(node) } else { name.trim().lines().next().unwrap_or_default().chars().take(24).collect() }
    }

    pub(super) fn mention_image(&self, id: &str, p: Palette, cx: &App) -> AnyElement {
        let Some(node) = self.node(id) else { return icon("eye-off", 14, p.secondary).into_any_element() };
        self.chat_thumbnail(node, false, p, cx)
    }

    pub(super) fn chat_thumbnail(&self, node: &Value, result: bool, p: Palette, cx: &App) -> AnyElement {
        let image = preview(node)
            .and_then(|path| self.store.read(cx).image(path))
            .map(ImageSource::from)
            .or_else(|| self.video_posters.get(node).map(|poster| ImageSource::from(poster.image.clone())));
        if let Some(image) = image {
            let image = img(image).object_fit(ObjectFit::Cover);
            if !result {
                return image.size(px(20.)).rounded(px(4.)).into_any_element();
            }
            return div()
                .relative()
                .size_full()
                .child(image.size_full())
                .when(media(node) == "video", |d| {
                    d.child(
                        div().absolute().bottom(px(2.)).left(px(2.)).bg(p.overlay_image).rounded_full().child(icon("play", 16, p.on_image)),
                    )
                })
                .into_any_element();
        }
        let glyph = match media(node) {
            "audio" => "music",
            "video" => "type-video",
            "tool" => "cube",
            "script" => "agent-script",
            "text" => "text",
            _ => "type-image",
        };
        icon(glyph, if result { 16 } else { 14 }, p.secondary).into_any_element()
    }

    fn chat_user(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .my(px(10.))
            .v_flex()
            .items_end()
            .gap(px(4.))
            .child(self.user_content(m, p, cx))
            .when(self.assistant.read_next.contains(&m.seq), |d| {
                d.child(div().t_caption().text_color(p.tertiary).child(t("agent.chat.readNext")))
            })
            .into_any_element()
    }

    fn chat_message(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let text = m.text().unwrap_or_default();
        if m.role == "user" {
            return self.chat_user(m, p, cx);
        }
        if m.kind == "text" && m.role != "event" {
            if let Some(end @ ("steps" | "duration" | "repeating" | "unavailable" | "internal" | "dailyLimit" | "noModel")) =
                m.content["end"].as_str()
            {
                let proceed = matches!(end, "steps" | "duration")
                    && self.assistant.session().is_some_and(|s| s.status == "idle" && !s.pending)
                    && self.assistant.messages.iter().rev().find(|m| m.content["edit"] != true).is_some_and(|last| last.seq == m.seq);
                return div()
                    .my(px(8.))
                    .p(px(10.))
                    .v_flex()
                    .gap(px(8.))
                    .rounded(px(10.))
                    .bg(p.background)
                    .t_body()
                    .child(t(&format!("canvasAgent.end.{end}")))
                    .children(self.assistant.unfinished(m.seq, end, p))
                    .when(proceed, |d| {
                        d.child(
                            button::outline("assistant-proceed", t("canvasAgent.end.continue"))
                                .small()
                                .disabled(self.assistant.saving)
                                .on_click(cx.listener(|this, _, window, cx| this.assistant_action(ChatAction::Continue, window, cx))),
                        )
                    })
                    .into_any_element();
            }
            return div()
                .my(px(12.))
                .min_w_0()
                .t_body()
                .child(TextView::markdown(
                    SharedString::from(format!("board-answer-{}-{}", self.assistant.current, m.seq)),
                    text.to_owned(),
                ))
                .into_any_element();
        }
        if pending(m) {
            return self.card_summary(m, p, cx);
        }
        if matches!(m.kind.as_str(), "question" | "confirmation") {
            return self.assistant_card(m, p, cx);
        }
        if m.kind == "todo" {
            let items = array(&m.content["items"]);
            let completed = items.iter().filter(|v| v["status"] == "completed").count();
            return div()
                .v_flex()
                .gap(px(5.))
                .my(px(8.))
                .t_caption()
                .child(div().text_color(p.secondary).child(format!("{}  {completed}/{}", t("agent.timeline.todos"), items.len())))
                .children(items.iter().enumerate().filter_map(|(index, item)| {
                    let title = item["title"].as_str()?;
                    let mark = match item["status"].as_str() {
                        Some("completed") => icon("checkbox-checked", 14, p.success).into_any_element(),
                        Some("in_progress") if self.assistant.log.active_todo == Some(m.seq) => {
                            steps::spinner(("canvas-todo", index), p.accent).into_any_element()
                        }
                        _ => icon("checkbox", 14, p.secondary).into_any_element(),
                    };
                    Some(div().h_flex().gap(px(6.)).items_center().child(mark).child(div().min_w_0().child(title.to_owned())))
                }))
                .into_any_element();
        }
        let label = match m.kind.as_str() {
            "operation" => operation(text),
            "event" => event_text(text),
            _ if m.role == "event" => event_text(text),
            _ => text.to_owned(),
        };
        let ids = targets(&m.content);
        div()
            .id(("board-log", m.seq as usize))
            .h_flex()
            .items_center()
            .gap(px(6.))
            .py(px(6.))
            .t_caption()
            .text_color(p.secondary)
            .child(div().flex_1().min_w_0().child(label))
            .when(!ids.is_empty(), |el| {
                el.cursor_pointer()
                    .hover(move |style| style.text_color(p.accent))
                    .child(icon("arrow-right", 14, p.secondary))
                    .on_click(cx.listener(move |this, _, _, cx| this.locate_targets(ids.clone(), cx)))
            })
            .into_any_element()
    }
}
