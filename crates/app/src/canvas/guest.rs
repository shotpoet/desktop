//! 本次画布保留的未提交文字。撤销访问或离开画布即清空，所在工作区失效时交给根视图展示

use super::*;
use gpui_kit::base::SelectableText;

/// 文字类别的语言包键与内容
pub(crate) type UnsavedEntry = (&'static str, String);

#[derive(Default)]
pub(super) struct Notes {
    entries: Vec<UnsavedEntry>,
    pub(super) names: HashMap<(Panel, String), String>,
    pub(super) project: Option<String>,
    pub(super) open: bool,
}

impl Notes {
    pub(super) fn any(&self) -> bool {
        self.project.is_some() || !self.entries.is_empty() || self.names.values().any(|value| !value.trim().is_empty())
    }

    fn texts(&self) -> Vec<(&'static str, &str)> {
        let mut entries: Vec<_> = self.entries.iter().map(|(label, value)| (*label, value.as_str())).collect();
        if let Some(name) = &self.project {
            entries.push(("canvas.projects.name", name));
        }
        for name in self.names.values() {
            let entry = ("canvasGuest.name", name.as_str());
            if !name.trim().is_empty() && !entries.contains(&entry) {
                entries.push(entry);
            }
        }
        entries
    }

    pub(super) fn add(&mut self, label: &'static str, text: &str) {
        if !text.trim().is_empty() && !self.entries.iter().any(|(kind, value)| *kind == label && value == text) {
            self.entries.push((label, text.to_owned()));
        }
    }

    fn fields(&mut self, label: &'static str, original: &Value, current: &Value, fields: &[&str]) {
        for &field in fields {
            if let Some(text) = current[field].as_str()
                && original[field] != text
            {
                self.add(label, text);
            }
        }
    }

    pub(super) fn node(&mut self, base: &Value, current: &Value) {
        self.fields("canvasGuest.name", base, current, &["name"]);
        self.fields("canvasGuest.text", base, current, &["text"]);
        if current["draft"]["prompt"] != base["draft"]["prompt"] {
            let content = inspector::prompt::content(&current["draft"]["prompt"]);
            self.add("canvasGuest.prompt", content.text());
        }
        self.fields("canvasGuest.audio", &base["draft"]["audio"], &current["draft"]["audio"], &["style", "lyrics"]);
        let (base, current) = (&base["script"], &current["script"]);
        self.fields("canvasGuest.script", base, current, &["title", "style"]);
        for group in ["shots", "characters", "scenes"] {
            for row in array(&current[group]) {
                let original = array(&base[group]).iter().find(|v| v["id"] == row["id"]).unwrap_or(&Value::Null);
                self.fields(
                    "canvasGuest.script",
                    original,
                    row,
                    &["name", "prompt", "action", "size", "camera", "light", "image", "video", "dialogue"],
                );
            }
        }
    }
}

impl Canvas {
    fn collect_text(&mut self, cx: &App) -> Notes {
        self.retain_pending_renames();
        self.retain_rename(None, cx);
        let mut notes = std::mem::take(&mut self.guest_notes);
        self.collect_guest_edits(&mut notes, cx);
        self.collect_guest_scene_names(&mut notes, cx);
        for text in self.comment_draft_texts(cx) {
            notes.add("canvasGuest.comment", &text);
        }
        notes
    }

    /// 失去工作区的访问权限时，在清空画布前收集自己尚未保存的文字
    pub(super) fn keep_unsaved_text(&mut self, cx: &App) {
        if self.guest || self.denied {
            return;
        }
        let mut notes = self.collect_text(cx);
        if let Some(name) = self.title_draft(cx) {
            notes.project = Some(name);
        }
        for node in self.pending_nodes() {
            let mut node = node.clone();
            node["name"] = Value::Null;
            notes.node(&Value::Null, &node);
        }
        self.collect_assistant_text(&mut notes, cx);
        self.collect_motion_requests(&mut notes, cx);
        self.collect_preset_text(&mut notes, cx);
        self.library.collect_text(&mut notes, cx);
        self.unsaved_text = notes.texts().into_iter().map(|(label, text)| (label, text.to_owned())).collect();
    }

    pub(crate) fn take_unsaved_text(&mut self, cx: &App) -> Vec<UnsavedEntry> {
        self.keep_unsaved_text(cx);
        std::mem::take(&mut self.unsaved_text)
    }

    pub(super) fn retain_guest_text(&mut self, cx: &mut Context<Self>) {
        if !self.guest || self.denied || self.read_only {
            return;
        }
        let previous = self.guest_notes.entries.len();
        let notes = self.collect_text(cx);
        if notes.entries.len() > previous || notes.names.values().any(|name| !name.is_empty()) {
            toast::show(cx, t("canvasGuest.changed"), false);
        }
        self.guest_notes = notes;
    }

    pub(super) fn guest_notes_dialog(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let notes = &self.guest_notes;
        if !notes.open || !notes.any() || self.denied {
            return None;
        }
        let hint = t(if notes.names.is_empty() && notes.project.is_none() { "canvasGuest.hint" } else { "canvasGuest.leave" });
        let readable = cx.weak_entity();
        let close = cx.listener(|_, _: &(), window, cx| {
            ui::dialog::leave_in(window, cx, |this, _, cx| {
                this.guest_notes.open = false;
                cx.notify();
            });
        });
        let close = std::rc::Rc::new(move |window: &mut Window, cx: &mut App| close(&(), window, cx));
        let dismiss = close.clone();
        let panel = text_panel(
            notes.texts(),
            hint,
            move |label, text, cx| {
                readable.upgrade().is_some_and(|canvas| {
                    let canvas = canvas.read(cx);
                    !canvas.denied && canvas.guest_notes.open && canvas.guest_notes.texts().contains(&(label, text))
                })
            },
            move |window, cx| close(window, cx),
            window,
            cx.theme(),
        );
        Some(ui::dialog::modal(window, cx.theme(), panel, move |window, cx| dismiss(window, cx)))
    }
}

/// 逐条列出未提交文字并提供复制，复制前用 `readable` 核对这条文字仍可读取
pub(crate) fn text_panel<'a>(
    texts: impl IntoIterator<Item = (&'static str, &'a str)>,
    hint: String,
    readable: impl Fn(&'static str, &str, &App) -> bool + Clone + 'static,
    close: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
    p: Palette,
) -> Div {
    let mut list = div().id("guest-note-list").v_flex().gap(px(12.)).max_h(window.viewport_size().height * 0.55).overflow_y_scroll();
    for (index, (label, value)) in texts.into_iter().enumerate() {
        let copy = value.to_owned();
        let readable = readable.clone();
        list = list.child(
            div()
                .v_flex()
                .flex_none()
                .gap(px(6.))
                .p(px(12.))
                .rounded(px(10.))
                .bg(p.surface_hover)
                .child(div().h_flex().justify_between().child(div().t_caption().text_color(p.secondary).child(t(label))).child(
                    button::outline(SharedString::from(format!("copy-guest-note-{index}")), t("canvasGuest.copy")).small().on_click(
                        move |_, _, cx| {
                            if readable(label, &copy, cx) {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                toast::show(cx, t("canvasGuest.copied"), true);
                            }
                        },
                    ),
                ))
                .child(
                    div()
                        .t_body()
                        .cursor_text()
                        .child(SelectableText::new(SharedString::from(format!("guest-note-{index}")), value.to_owned())),
                ),
        );
    }
    div()
        .w(px(540f32.min(f32::from(window.viewport_size().width) - 32.)))
        .p(px(24.))
        .v_flex()
        .gap(px(12.))
        .rounded(px(20.))
        .bg(p.surface)
        .shadow(p.dialog())
        .text_color(p.primary)
        .child(
            div()
                .h_flex()
                .justify_between()
                .child(div().t_title().child(t("canvasGuest.title")))
                .child(tool("guest-note-close", "close", "common.close", false, p).on_click(move |_, window, cx| close(window, cx))),
        )
        .child(div().t_body().text_color(p.secondary).child(hint))
        .child(list)
}
