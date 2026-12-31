//! 对话附件与文件引用共用画布资源库

use super::*;
use crate::images::Thumb;
use gpui_kit::base::SelectableText;
use std::collections::{HashMap, HashSet};

struct File {
    name: String,
    icon: &'static str,
    cover: Option<String>,
}

#[derive(Default)]
pub(in crate::canvas::assistant) struct ChatFiles {
    checked: HashSet<String>,
    visible: HashMap<String, Option<File>>,
}

fn attachments(content: &Value) -> impl Iterator<Item = &str> {
    array(&content["files"]).iter().filter_map(Value::as_str).filter(|id| !id.is_empty())
}

fn file_ids(content: &Value) -> impl Iterator<Item = &str> {
    attachments(content).chain(array(&content["mentions"]).iter().filter_map(|item| item["file"].as_str().filter(|id| !id.is_empty())))
}

impl Canvas {
    fn can_read_chat_files(&self, cx: &App) -> bool {
        self.chat_open && self.agent_enabled(cx) && self.can_import(cx) && !self.board.is_empty() && self.assistant.session().is_some()
    }

    pub(in crate::canvas) fn ensure_chat_files(&mut self, cx: &mut Context<Self>) {
        self.update_chat_files(false, cx);
    }

    pub(in crate::canvas) fn load_chat_thumbnails(&mut self, cx: &mut Context<Self>) {
        self.update_chat_files(true, cx);
    }

    fn update_chat_files(&mut self, refreshed: bool, cx: &mut Context<Self>) {
        if !self.can_read_chat_files(cx) {
            self.assistant.files.visible.clear();
            return;
        }
        let ids: HashSet<&str> =
            self.assistant.messages.iter().filter(|m| m.role == "user" && in_log(m)).flat_map(|m| file_ids(&m.content)).collect();
        let files = &mut self.assistant.files;
        if !refreshed && ids.len() == files.visible.len() && ids.iter().all(|id| files.visible.contains_key(*id)) {
            return;
        }
        files.visible.clear();
        if ids.is_empty() {
            return;
        }
        let mut covers = HashSet::new();
        for item in self.library.prompt_files("").filter(|item| ids.contains(item.id())) {
            let icon = match item.kind.as_str() {
                "audio" => "music",
                "video" => "type-video",
                _ => "type-image",
            };
            let cover = item.cover();
            covers.extend(cover.iter().cloned());
            files.visible.insert(item.id().to_owned(), Some(File { name: item.name.clone(), icon, cover }));
        }
        let status = self.library.reference_status();
        let mut fetch = false;
        for id in ids {
            let missing = files.visible.entry(id.to_owned()).or_default().is_none();
            // 等正在读取的资源库返回后，再检查本轮新增的附件
            if status != Some("canvas.addTo.loading") && files.checked.insert(id.to_owned()) && missing {
                fetch = true;
            }
        }
        if !covers.is_empty() {
            self.store.update(cx, |store, cx| store.ensure_images(covers.into_iter().collect(), cx));
        }
        if fetch && status.is_none() {
            self.fetch_resources(cx);
        }
    }

    fn chat_file(&self, id: &str) -> Option<&File> {
        self.assistant.files.visible.get(id)?.as_ref()
    }

    fn file_preview(&self, id: &str) -> Option<Large> {
        self.chat_file(id)?.cover.clone().map(Large::Path)
    }

    fn file_thumb(&self, id: &str, size: f32, p: Palette, cx: &App) -> AnyElement {
        let file = self.chat_file(id);
        let img = file.and_then(|file| file.cover.as_ref()).and_then(|path| self.store.read(cx).image(path));
        if let Some(image) = img {
            return gpui_kit::img(image).size(px(size)).flex_none().rounded(px(5.)).object_fit(ObjectFit::Cover).into_any_element();
        }
        icon(file.map_or("upload", |f| f.icon), if size > 20. { 20 } else { 14 }, p.secondary).into_any_element()
    }

    pub(in crate::canvas::assistant) fn chat_files_notice(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let files = &self.assistant.files.visible;
        if files.is_empty() || self.assistant.messages.is_empty() || !self.can_read_chat_files(cx) {
            return None;
        }
        let status = self.library.reference_status();
        if status == Some("canvas.addTo.loading") {
            return None;
        }
        let missing = status.is_some() && files.values().any(Option::is_none);
        let failed = files
            .values()
            .flatten()
            .filter_map(|file| file.cover.as_ref())
            .any(|path| matches!(self.store.read(cx).images.get(path), Some(Thumb::Failed)));
        if !failed && !missing {
            return None;
        }
        let request = self.assistant.request_id();
        Some(
            div()
                .h_flex()
                .items_center()
                .p(px(12.))
                .gap(px(8.))
                .child(div().flex_1().t_caption().text_color(p.warning).child(t("canvasAgent.composer.loadFailed")))
                .child(button::outline("board-chat-files-retry", t("common.retry")).small().on_click(cx.listener(
                    move |this, _, _, cx| {
                        if this.assistant.request_id() != request || !this.can_read_chat_files(cx) {
                            return;
                        }
                        if failed {
                            this.store.read(cx).images.forget_failed();
                            this.load_chat_thumbnails(cx);
                        }
                        if missing {
                            this.fetch_resources(cx);
                        }
                        cx.notify();
                    },
                ))),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Reference<'a> {
    Node(&'a str),
    File(&'a str),
    Model(&'a str),
}

impl Canvas {
    fn file_name(&self, id: &str) -> String {
        self.chat_file(id).map(|f| f.name.clone()).unwrap_or_else(|| id.rsplit('/').next().unwrap_or(id).to_owned())
    }

    pub(super) fn user_content(&self, m: &Message, p: Palette, cx: &Context<Self>) -> Div {
        let text = m.text().unwrap_or_default();
        let mut seen = HashSet::new();
        let mentions = array(&m.content["mentions"])
            .iter()
            .filter_map(|item| {
                let target = item["file"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(Reference::File)
                    .or_else(|| item["node"].as_str().filter(|id| !id.is_empty()).map(Reference::Node))
                    .or_else(|| item["model"].as_str().filter(|id| !id.is_empty()).map(Reference::Model))?;
                if !seen.insert(target) {
                    return None;
                }
                let name = match target {
                    Reference::Node(id) => self.assistant_node_name(id),
                    Reference::File(id) => self.file_name(id),
                    Reference::Model(id) => self.store.read(cx).model(id).map_or_else(|| id.to_owned(), |model| model.name.clone()),
                };
                Some((target, format!("@{name}")))
            })
            .collect::<Vec<_>>();

        let mut inline = HashSet::new();
        let mut highlights = Vec::new();
        let mut ranges = Vec::new();
        let mut nodes = Vec::new();
        let mut end = 0;
        for (at, _) in text.match_indices('@') {
            if at < end {
                continue;
            }
            // 同名前缀优先匹配完整的长名称
            let Some((target, token)) = mentions
                .iter()
                .rev()
                .filter(|(_, token)| text[at..].starts_with(token))
                .max_by_key(|(target, token)| (token.len(), !inline.contains(target)))
            else {
                continue;
            };
            end = at + token.len();
            inline.insert(*target);
            highlights.push((at..end, HighlightStyle { color: Some(p.accent.into()), ..Default::default() }));
            if let Reference::Node(id) = target {
                ranges.push(at..end);
                nodes.push((*id).to_owned());
            }
        }

        let mut bubble = div().v_flex().min_w_0().ml(px(20.)).gap(px(5.)).bg(p.background).px(px(12.)).py(px(8.)).rounded(px(16.)).t_body();
        let mut shown = HashSet::new();
        let mut media = div().h_flex().flex_wrap().items_center().gap(px(4.));
        for id in attachments(&m.content).chain(mentions.iter().filter_map(|(target, _)| match target {
            Reference::File(id) if inline.contains(target) => Some(*id),
            _ => None,
        })) {
            if !shown.insert(id) {
                continue;
            }
            let name = self.file_name(id);
            let caption = !inline.contains(&Reference::File(id));
            media = media.child(
                div()
                    .id(SharedString::from(format!("file-{}-{}", m.seq, shown.len())))
                    .h_flex()
                    .max_w_full()
                    .items_center()
                    .gap(px(6.))
                    .p(px(4.))
                    .rounded(px(8.))
                    .bg(p.surface)
                    .map(|d| match self.file_preview(id) {
                        Some(image) => d.tooltip(crate::chat::preview(self.store.clone(), image)),
                        None => d.tooltip(tooltip::text(name.clone())),
                    })
                    .child(self.file_thumb(id, 44., p, cx))
                    .when(caption, |d| d.child(div().t_caption().min_w_0().truncate().child(name))),
            );
        }
        if !shown.is_empty() {
            bubble = bubble.child(media);
        }
        if !text.is_empty() {
            let body = SelectableText::new(SharedString::from(format!("board-user-{}-{}", self.assistant.current, m.seq)), text.to_owned())
                .highlights(highlights);
            let mut body = div().relative().cursor_text().child(body);
            if !ranges.is_empty() {
                let this = cx.weak_entity();
                let session = self.assistant.current.clone();
                let store = self.store.clone();
                let spots: Vec<_> = ranges.iter().cloned().zip(nodes.iter().map(|id| self.node_preview(id))).collect();
                // 透明的同一段文字盖在可选文字上，只负责引用的点击与悬停大图
                let links = InteractiveText::new(("board-user", m.seq as usize), StyledText::new(text.to_owned()))
                    .tooltip(move |at, window, cx| {
                        let image = spots.iter().find(|(range, _)| range.contains(&at))?.1.clone()?;
                        Some(crate::chat::preview(store.clone(), image)(window, cx))
                    })
                    .on_click(ranges, move |index, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if this.can_read_chat_files(cx) && this.assistant.current == session {
                                this.locate_targets(vec![Target::Node(nodes[index].clone())], cx);
                            }
                        });
                    });
                body = body.child(div().absolute().inset_0().text_color(transparent_black()).child(links));
            }
            bubble = bubble.child(body);
        }
        for (i, (target, token)) in mentions.into_iter().enumerate() {
            if inline.contains(&target) {
                continue;
            }
            let row = div()
                .id(SharedString::from(format!("ref-{}-{i}", m.seq)))
                .h_flex()
                .min_w_0()
                .items_center()
                .gap(px(5.))
                .text_color(p.accent)
                .t_caption();
            let image = match target {
                Reference::File(id) => self.file_preview(id),
                Reference::Node(id) => self.node_preview(id),
                Reference::Model(_) => None,
            };
            let row = row.when_some(image, |d, image| d.tooltip(crate::chat::preview(self.store.clone(), image)));
            let label = div().truncate().min_w_0().child(token);
            match target {
                Reference::File(id) if !shown.contains(id) => {
                    bubble = bubble.child(row.child(self.file_thumb(id, 20., p, cx)).child(label));
                }
                Reference::Model(_) => bubble = bubble.child(row.child(icon("cube", 16, p.accent)).child(label)),
                Reference::Node(id) => {
                    let id = id.to_owned();
                    bubble = bubble.child(
                        row.cursor_pointer()
                            .child(self.mention_image(&id, p, cx))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.locate_targets(vec![Target::Node(id.clone())], cx))),
                    );
                }
                _ => {}
            }
        }
        let skill = &m.content["skill"];
        if let Some(name) = [&skill["name"], &skill["key"]].into_iter().filter_map(Value::as_str).find(|name| !name.is_empty()) {
            bubble = bubble.child(div().h_flex().child(crate::chat::skill_chip(name.to_owned(), p)));
        }
        bubble
    }
}
