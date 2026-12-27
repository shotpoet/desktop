//! 角色配音只列当前型号的内置音色

use super::*;
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};

pub(super) struct Search {
    query: Entity<InputState>,
    scroll: ScrollHandle,
    index: usize,
}

impl Search {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Canvas>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvas.audio.searchVoices")));
        cx.subscribe_in(&query, window, |this, query, event: &InputEvent, window, cx| {
            let Some(search) = this.library.editor.as_mut().and_then(|edit| edit.voice_search.as_mut()).filter(|s| s.query == *query)
            else {
                return;
            };
            match event {
                InputEvent::Change => {
                    search.index = 0;
                    search.scroll.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if !query.read(cx).is_composing() => this.select_character_voice(None, window, cx),
                _ => {}
            }
        })
        .detach();
        query.update(cx, |input, cx| input.focus(window, cx));
        Self { query, scroll: ScrollHandle::new(), index: 0 }
    }

    pub(super) fn list(&self, voices: &[Value], selected: &Value, p: Palette, cx: &Context<Canvas>) -> Div {
        let rows = Canvas::builtin_voices(voices, &self.query.read(cx).value());
        let mut list = div().id("character-voice-list").h(px(144.)).overflow_y_scroll().track_scroll(&self.scroll);
        if rows.is_empty() {
            list = list.child(div().p(px(8.)).t_caption().text_color(p.secondary).child(t("canvas.audio.noVoices")));
        }
        for (index, (id, name, note)) in rows.into_iter().enumerate() {
            let chosen = selected == &id;
            let row = ui::menu::row(("choose-character-voice", index), p, index == self.index)
                .role(Role::Button)
                .aria_label(format!("{name} {note}"))
                .aria_selected(chosen);
            list = list.child(
                Canvas::voice_row(row, name, note, chosen, p)
                    .on_click(cx.listener(move |this, _, window, cx| this.select_character_voice(Some(&id), window, cx))),
            );
        }
        div()
            .v_flex()
            .gap(px(6.))
            .flex_none()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step_character_voice(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step_character_voice(1, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if let Some(edit) = this.library.editor.as_mut() {
                    edit.choices = None;
                    edit.voice_search = None;
                }
                this.focus.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().h_flex().child(super::form::input(&self.query, false, p)))
            .child(list)
    }
}

impl Canvas {
    fn character_voice_options(&self, cx: &App) -> Vec<(String, String, String)> {
        let Some(edit) = self.library.editor.as_ref() else { return vec![] };
        let Some(search) = edit.voice_search.as_ref() else { return vec![] };
        let Some(model) = self.library.speech.iter().find(|model| model["id"] == edit.voice["model"]) else { return vec![] };
        Self::builtin_voices(array(&model["voices"]), &search.query.read(cx).value())
    }

    fn step_character_voice(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.character_voice_options(cx).len();
        let Some(search) = self.library.editor.as_mut().and_then(|edit| edit.voice_search.as_mut()) else { return };
        if search.query.read(cx).is_composing() {
            return;
        }
        search.index = search.index.saturating_add_signed(delta).min(count.saturating_sub(1));
        search.scroll.scroll_to_item(search.index);
        cx.stop_propagation();
        cx.notify();
    }

    fn select_character_voice(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.saving() || !self.can_import(cx) || self.panel != Some(Panel::Library) {
            return;
        }
        let options = self.character_voice_options(cx);
        let Some(edit) = self.library.editor.as_mut() else { return };
        let Some(search) = &edit.voice_search else { return };
        let selected = match id {
            Some(id) => options.iter().find(|(voice, _, _)| voice == id),
            None => options.get(search.index),
        };
        let Some((voice, _, _)) = selected else { return };
        edit.voice["spec"]["voice"] = json!(voice);
        edit.choices = None;
        edit.voice_search = None;
        self.focus.focus(window, cx);
        cx.notify();
    }
}
