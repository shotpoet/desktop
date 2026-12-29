//! 对话中的节点、模型与资源库引用，只加载当前分类、当前页的缩略图

use super::*;
use gpui_kit::component::input::InlineToken;
use shotpoet_core::api::models::Kind;

const PAGE: usize = 5;

#[derive(Default)]
pub(super) struct Picker {
    pub(super) hidden: bool,
    kind: &'static str,
    page: usize,
    active: usize,
}

struct Choice {
    id: String,
    name: String,
    cover: Option<String>,
    model: Option<Kind>,
}

impl Canvas {
    pub(super) fn mention_issue(&self, mentions: &[Mention], cx: &App) -> Option<&'static str> {
        if mentions.iter().filter_map(|mention| mention.model.as_deref()).any(|id| {
            !self.assistant.models.supported
                || self.store.read(cx).model(id).is_none_or(|model| !matches!(model.kind, Kind::Image | Kind::Video))
        }) {
            return Some("errors.generation.modelUnavailable");
        }
        let mut files = mentions.iter().filter_map(|mention| mention.file.as_deref());
        files
            .any(|id| !self.library.reference_files("").any(|file| file.id() == id))
            .then(|| self.library.reference_status().unwrap_or("errors.agent.libraryFileMissing"))
    }

    fn suggestions(&self, query: &str, cx: &App) -> Vec<Choice> {
        let picker = &self.assistant.composer.picker;
        let skip = picker.page * PAGE;
        if matches!(picker.kind, "" | "model") {
            let include_models = self.assistant.models.supported && (picker.kind == "model" || !query.is_empty());
            let models = if include_models { self.store.read(cx).acct.models.as_slice() } else { &[] };
            let choices = [Kind::Image, Kind::Video]
                .into_iter()
                .flat_map(|kind| models.iter().filter(move |model| model.kind == kind && !model.id.is_empty()))
                .filter(|model| query.is_empty() || model.name.to_lowercase().contains(query) || model.id.to_lowercase().contains(query))
                .map(|model| Choice { id: model.id.clone(), name: model.name.clone(), cover: None, model: Some(model.kind) });
            let nodes = if picker.kind.is_empty() { self.nodes.as_slice() } else { &[] };
            nodes
                .iter()
                .rev()
                .filter(|node| node["upload"]["output"]["pending"] != true)
                .map(key)
                .filter(|id| !id.is_empty() && (query.is_empty() || self.assistant_node_name(id).to_lowercase().contains(query)))
                .map(|id| Choice { id: id.into(), name: self.assistant_node_name(id), cover: None, model: None })
                .chain(choices)
                .skip(skip)
                .take(PAGE + 1)
                .collect()
        } else {
            self.library
                .reference_files(query)
                .filter(|file| file.kind == picker.kind)
                .skip(skip)
                .take(PAGE + 1)
                .map(|file| Choice { id: file.id().into(), name: file.name.clone(), cover: file.cover(), model: None })
                .collect()
        }
    }

    pub(super) fn update_mention_query(&mut self, cx: &mut Context<Self>) {
        let composer = &mut self.assistant.composer;
        composer.picker.hidden = false;
        composer.picker.active = 0;
        composer.picker.page = 0;
        if composer.query(cx).is_none() {
            composer.picker.kind = "";
        }
        self.load_mention_thumbnails(cx);
    }

    pub(in crate::canvas) fn load_mention_thumbnails(&self, cx: &mut Context<Self>) {
        let composer = &self.assistant.composer;
        if !self.chat_open || matches!(composer.picker.kind, "" | "model") || !self.can_import(cx) {
            return;
        }
        let Some((_, query)) = composer.query(cx) else { return };
        let paths = self.suggestions(&query, cx).into_iter().take(PAGE).filter_map(|item| item.cover).collect();
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
    }

    fn show_choices(&mut self, kind: &'static str, page: usize, reload: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.assistant.saving {
            return;
        }
        self.assistant.composer.picker = Picker { kind, page, ..Default::default() };
        if let Some(editor) = &self.assistant.composer.input {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        if kind == "model" && reload {
            self.store.update(cx, |store, cx| store.load_models(cx));
        } else if !kind.is_empty() && reload {
            self.fetch_resources(cx);
        }
        self.load_mention_thumbnails(cx);
        cx.notify();
    }

    fn choose_reference(&mut self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>) {
        let composer = &self.assistant.composer;
        if self.assistant.saving || !self.chat_open || !self.can_import(cx) {
            return;
        }
        let Some((start, query)) = composer.query(cx) else { return };
        let Some(editor) = &composer.input else { return };
        let Some(choice) =
            self.suggestions(&query, cx).into_iter().find(|current| current.id == choice.id && current.model == choice.model)
        else {
            return;
        };
        let key = if choice.model.is_some() {
            format!("model:{}", choice.id)
        } else if composer.picker.kind.is_empty() {
            format!("node:{}", choice.id)
        } else {
            if composer.reading {
                return;
            }
            let refs = composer.file_refs(cx);
            if !refs.contains(&choice.id) && refs.len() + composer.files.len() >= attachments::LIMIT {
                toast::error(cx, attachments::too_many());
                return;
            }
            format!("file:{}", choice.id)
        };
        let token = InlineToken::new(key, format!("@{}", choice.name)).with_label(choice.name);
        editor.update(cx, |editor, cx| {
            if editor.replace_range_with_token(start..editor.cursor(), token, window, cx).is_ok() {
                editor.insert(" ", window, cx);
                editor.focus(window, cx);
            }
        });
        self.assistant.composer.picker = Picker::default();
        cx.notify();
    }

    pub(super) fn mention_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((_, query)) = self.assistant.composer.query(cx) else { return false };
        let items = self.suggestions(&query, cx);
        let picker = &mut self.assistant.composer.picker;
        let count = items.len().min(PAGE);
        let active = picker.active.min(count.saturating_sub(1));
        match key {
            "escape" => picker.hidden = true,
            "up" if count > 0 => picker.active = (active + count - 1) % count,
            "down" if count > 0 => picker.active = (active + 1) % count,
            "enter" | "tab" if count > 0 => self.choose_reference(&items[active], window, cx),
            "enter" => {}
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn mention_picker(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let composer = &self.assistant.composer;
        let (_, query) = composer.query(cx)?;
        let picker = &composer.picker;
        let kind = picker.kind;
        let page = picker.page;
        let items = self.suggestions(&query, cx);
        let mut tabs = div().h_flex().items_center().flex_wrap().gap(px(3.));
        for (key, label) in [("", "canvas.add.nodes"), ("model", "composer.models"), ("image", "common.image"), ("video", "common.video")] {
            if key == "model" && !self.assistant.models.supported {
                continue;
            }
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("chat-ref-{key}")))
                    .t_caption()
                    .px(px(7.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(kind == key, |d| d.bg(p.surface).text_color(p.accent))
                    .hover(move |d| d.bg(p.surface_hover))
                    .child(t(label))
                    .on_click(cx.listener(move |this, _, window, cx| this.show_choices(key, 0, true, window, cx))),
            );
        }
        tabs = tabs.child(div().flex_1());
        if !kind.is_empty() {
            tabs = tabs.child(
                live::action("chat-ref-refresh", "sync", "canvasLibrary.refresh", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.show_choices(kind, 0, true, window, cx))),
            );
        }
        if page > 0 {
            tabs = tabs.child(
                live::action("chat-ref-prev", "chevron-left", "common.previous", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.show_choices(kind, page - 1, false, window, cx))),
            );
        }
        if items.len() > PAGE {
            tabs = tabs.child(
                live::action("chat-ref-next", "chevron-right", "common.next", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.show_choices(kind, page + 1, false, window, cx))),
            );
        }
        let mut choices = div().v_flex().gap(px(3.)).child(tabs);
        if let Some(status) = if matches!(kind, "" | "model") { None } else { self.library.reference_status() } {
            choices = choices.child(div().t_caption().text_color(p.secondary).child(t(status)));
        } else if items.is_empty() {
            choices = choices.child(div().t_caption().text_color(p.secondary).child(t("canvas.add.empty")));
        }
        let active = picker.active.min(items.len().min(PAGE).saturating_sub(1));
        let rows = items.into_iter().take(PAGE).enumerate().map(|(index, item)| {
            let image = if item.model.is_some()
                && let Some(model) = self.store.read(cx).model(&item.id)
            {
                models::model_icon(model, self.store.read(cx), p)
            } else if kind.is_empty() {
                self.mention_image(&item.id, p, cx)
            } else if let Some(image) = item.cover.as_deref().and_then(|path| self.store.read(cx).image(path)) {
                img(image).size(px(20.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
            } else {
                icon(if kind == "video" { "type-video" } else { "type-image" }, 14, p.secondary).into_any_element()
            };
            div()
                .id(("chat-suggest", index))
                .h_flex()
                .items_center()
                .gap(px(5.))
                .px(px(6.))
                .py(px(4.))
                .t_caption()
                .rounded(px(8.))
                .cursor_pointer()
                .when(index == active, |d| d.bg(p.surface))
                .hover(move |d| d.bg(p.surface_hover))
                .child(image)
                .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                .when_some(item.model, |row, kind| {
                    row.child(div().text_color(p.tertiary).child(t(if kind == Kind::Video { "common.video" } else { "common.image" })))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.choose_reference(&item, window, cx)))
        });
        Some(choices.child(div().id("assistant-suggestions").max_h(px(140.)).overflow_y_scroll().children(rows)))
    }
}
