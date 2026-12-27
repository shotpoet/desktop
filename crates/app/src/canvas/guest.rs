//! 访客降为只读时，仅保留本次编辑的文字。撤销分享或离开画布即清空

use super::*;
use gpui_kit::base::SelectableText;

#[derive(Default)]
pub(super) struct Notes {
    entries: Vec<(&'static str, String)>,
    pub(super) open: bool,
}

impl Notes {
    pub(super) fn any(&self) -> bool {
        !self.entries.is_empty()
    }

    fn add(&mut self, label: &'static str, text: &str) {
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
        let mut notes = std::mem::take(&mut self.guest_notes);
        let previous = notes.entries.len();
        self.collect_guest_edits(&mut notes);
        for text in self.comment_draft_texts(cx) {
            notes.add("canvasGuest.comment", &text);
        }
        if let Some((panel, id, input)) = &self.manage.rename {
            let (items, field) = if *panel == Panel::Frame { (&self.frames, "title") } else { (&self.groups, "name") };
            let value = input.read(cx).value().to_string();
            if items.iter().any(|item| key(item) == id && item[field] != value.as_str()) {
                notes.add("canvasGuest.name", &value);
            }
        }
        if notes.entries.len() > previous {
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
        for (index, (label, value)) in notes.entries.iter().enumerate() {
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
                                if !this.denied
                                    && let Some((_, text)) = this.guest_notes.entries.get(index)
                                {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                    toast::show(cx, t("canvasGuest.copied"), true);
                                }
                            }),
                        ),
                    ))
                    .child(
                        div()
                            .t_body()
                            .cursor_text()
                            .child(SelectableText::new(SharedString::from(format!("guest-note-{index}")), value.clone())),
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
            .child(div().t_body().text_color(p.secondary).child(t("canvasGuest.hint")))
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
