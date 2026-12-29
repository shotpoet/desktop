//! 本次画布保留的未提交文字。撤销访问或离开画布即清空

use super::*;
use gpui_kit::base::SelectableText;

#[derive(Default)]
pub(super) struct Notes {
    entries: Vec<(&'static str, String)>,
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
        let prompt = |value: &Value| array(&value["draft"]["prompt"]).iter().filter_map(Value::as_str).collect::<String>();
        let text = prompt(current);
        if text != prompt(base) {
            self.add("canvasGuest.prompt", &text);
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
    pub(super) fn retain_guest_text(&mut self, cx: &mut Context<Self>) {
        if !self.guest || self.denied || self.read_only {
            return;
        }
        self.retain_pending_renames();
        self.retain_rename(None, cx);
        let mut notes = std::mem::take(&mut self.guest_notes);
        let previous = notes.entries.len();
        self.collect_guest_edits(&mut notes);
        self.collect_guest_scene_names(&mut notes);
        for text in self.comment_draft_texts(cx) {
            notes.add("canvasGuest.comment", &text);
        }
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
        let p = cx.theme();
        let mut list = div().id("guest-note-list").v_flex().gap(px(12.)).max_h(window.viewport_size().height * 0.55).overflow_y_scroll();
        for (index, (label, value)) in notes.texts().into_iter().enumerate() {
            let copy = value.to_owned();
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
                            cx.listener(move |this, _, _, cx| {
                                if !this.denied && this.guest_notes.open && this.guest_notes.texts().contains(&(label, copy.as_str())) {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                    toast::show(cx, t("canvasGuest.copied"), true);
                                }
                            }),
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
        let panel = div()
            .w(px(540f32.min(f32::from(window.viewport_size().width) - 32.)))
            .p(px(24.))
            .v_flex()
            .gap(px(12.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(div().h_flex().justify_between().child(div().t_title().child(t("canvasGuest.title"))).child(
                tool("guest-note-close", "close", "common.close", false, p).on_click(cx.listener(|this, _, _, cx| {
                    this.guest_notes.open = false;
                    cx.notify();
                })),
            ))
            .child(div().t_body().text_color(p.secondary).child(t(if notes.names.is_empty() && notes.project.is_none() {
                "canvasGuest.hint"
            } else {
                "canvasGuest.leave"
            })))
            .child(list);
        let canvas = cx.weak_entity();
        Some(ui::dialog::modal(window, p, panel, move |_, cx| {
            let _ = canvas.update(cx, |this, cx| {
                this.guest_notes.open = false;
                cx.notify();
            });
        }))
    }
}
