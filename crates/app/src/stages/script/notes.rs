//! 选中文字后直接提问或保存批注，汇总发送按当前项目的批注标识处理

use shotpoet_core::agent::{ProjectNote, ScriptNoteInput, Workspace};

use super::marks::Jump;
use super::screen::count;
use super::storyboard::episode_tag;
use super::*;

pub(super) struct Draft {
    input: Entity<TextareaState>,
    bounds: Bounds<Pixels>,
    selection: ScriptNoteInput,
}

fn location(note: &ProjectNote, episodes: &[Episode]) -> String {
    if note.doc != "screenplay" {
        return t(if note.doc == "worldview" { "agent.script.worldview" } else { "agent.script.overview" });
    }
    let name = t("agent.script.screenplay");
    match episodes.iter().find(|ep| ep.key == note.episode) {
        Some(item) => format!("{name} · {}", episode_tag(item.number)),
        None => name,
    }
}

fn message(notes: &[&ProjectNote], episodes: &[Episode]) -> String {
    let mut lines = vec![t("agent.notes.message")];
    for (index, note) in notes.iter().enumerate() {
        let mut quote = note.quote.chars().take(200).collect::<String>();
        if quote.len() < note.quote.len() {
            quote.push('…');
        }
        lines.push(t_with(
            "agent.notes.messageItem",
            &[
                ("index", (index + 1).to_string()),
                ("place", location(note, episodes)),
                ("quote", quote.split_whitespace().collect::<Vec<_>>().join(" ")),
                ("note", note.note.clone()),
            ],
        ));
    }
    lines.join("\n")
}

fn doc_tab(note: &ProjectNote, board: &Workspace) -> Tab {
    match note.doc.as_str() {
        "worldview" => Tab::Worldview,
        "screenplay" => Tab::Screenplay,
        _ if board.script.as_ref().is_some_and(|story| !story.body.contains(&note.quote) && story.worldview.contains(&note.quote)) => {
            Tab::Worldview
        }
        _ => Tab::Story,
    }
}

impl ScriptStage {
    pub(super) fn document_notes<'a>(&self, board: &'a Workspace) -> Vec<&'a ProjectNote> {
        board
            .notes
            .iter()
            .filter(|note| {
                doc_tab(note, board) == self.tab && (self.tab != Tab::Screenplay || self.docs.episode.as_ref() == Some(&note.episode))
            })
            .collect()
    }

    fn start_note(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, _)) = self.picked(cx) else { return };
        let Some(editor) = self.editor(self.tab) else { return };
        let model = &editor.read(cx).model;
        let (doc, episode) = match self.tab {
            Tab::Story => ("story", None),
            Tab::Worldview => ("worldview", None),
            Tab::Screenplay => ("screenplay", self.docs.episode.clone()),
            _ => return,
        };
        let selection = ScriptNoteInput {
            doc: doc.into(),
            episode,
            position: marks::position(&model.doc, model.ordered().0),
            quote: text.chars().take(MAX_QUOTE).collect(),
            note: String::new(),
        };
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.notes.placeholder")));
        cx.subscribe(&input, |this, source, event: &InputEvent, cx| {
            if this.note.as_ref().is_none_or(|draft| draft.input.entity_id() != source.entity_id()) {
                return;
            }
            match event {
                InputEvent::PressEnter { secondary: true, .. } => this.save_note(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        })
        .detach();
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.note = Some(Draft { selection, input, bounds });
        cx.notify();
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(draft)) = (self.project.clone(), &self.note) else { return };
        if !self.writable(cx) || self.store.read(cx).busy_notes(&project) || draft.input.read(cx).is_composing() {
            return;
        }
        let mut item = draft.selection.clone();
        item.note = draft.input.read(cx).value().trim().to_owned();
        if item.note.is_empty() || item.note.chars().count() > 1000 || (item.doc == "screenplay" && item.episode != self.docs.episode) {
            return;
        }
        let input = draft.input.clone();
        let task = self.store.update(cx, |store, cx| store.add_script_note(project.clone(), item, cx));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref() != Some(&project) || this.note.as_ref().is_none_or(|draft| draft.input != input) {
                    return;
                }
                match result {
                    Ok(()) => this.note = None,
                    Err(error) => this.notify_failure(failure_text(&error, "agent.notes.addFailed"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn selection_pill(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, bounds) = self.picked(cx)?;
        let keep = self.keep.clone();
        let at = point((bounds.center().x - px(88.)).max(px(8.)), (bounds.top() - px(8.)).max(px(40.)));
        let pill = |id: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(id)
                .h_flex()
                .h(px(32.))
                .px(px(10.))
                .gap(px(4.))
                .items_center()
                .rounded(px(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.surface_hover))
                .t_caption()
                .font_weight(MEDIUM)
                .text_color(p.primary)
                .child(icon(glyph, 16, p.primary))
                .child(t(label))
        };
        let actions = div()
            .h_flex()
            .items_center()
            .rounded(px(10.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .child(canvas(move |bounds, _, _| keep.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(pill("script-ask", "nav-agent", "agent.workspace.askAgent").on_click(cx.listener(move |this, _, window, cx| {
                if this.writable(cx) {
                    this.ask(text.clone(), "", bounds, window, cx);
                }
            })))
            .child(div().w(px(1.)).h(px(16.)).bg(p.alpha2))
            .child(
                pill("script-note", "feedback", "agent.notes.add")
                    .on_click(cx.listener(move |this, _, window, cx| this.start_note(bounds, window, cx))),
            );
        Some(
            deferred(anchored().position(at).anchor(Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(actions))
                .with_priority(2)
                .into_any_element(),
        )
    }

    pub(super) fn note_popup(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.note.as_ref()?;
        let project = self.project.as_deref()?;
        let busy = self.store.read(cx).busy_notes(project);
        let text = draft.input.read(cx).value();
        let count = text.chars().count();
        let at = point(draft.bounds.center().x - px(160.), draft.bounds.bottom() + px(8.));
        let popup = div()
            .v_flex()
            .w(px(320.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .when(!busy, |el| {
                el.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.note = None;
                    cx.notify();
                }))
            })
            .child(
                div()
                    .t_caption()
                    .line_clamp(2)
                    .text_color(p.tertiary)
                    .child(t_with("agent.workspace.quote", &[("text", draft.selection.quote.clone())])),
            )
            .child(Textarea::new(&draft.input).h(px(80.)).disabled(busy))
            .child(
                div()
                    .h_flex()
                    .gap(px(6.))
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .t_caption()
                            .flex_1()
                            .text_color(if count > 1000 { p.warning } else { p.tertiary })
                            .child(format!("{count}/1000")),
                    )
                    .child(button::outline("script-note-cancel", t("common.cancel")).small().disabled(busy).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.note = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        button::primary("script-note-save", t("agent.notes.save"))
                            .small()
                            .disabled(busy || text.trim().is_empty() || count > 1000)
                            .on_click(cx.listener(|this, _, _, cx| this.save_note(cx))),
                    ),
            );
        Some(
            deferred(anchored().position(at).anchor(Anchor::TopLeft).snap_to_window_with_margin(px(16.)).child(popup))
                .with_priority(2)
                .into_any_element(),
        )
    }

    pub(super) fn notes_button(&self, p: Palette, busy: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let has_notes = self.store.read(cx).board.as_ref().is_some_and(|board| !board.notes.is_empty());
        Self::head_button("script-notes", "feedback", t("agent.notes.title"), busy, p)
            .relative()
            .when(has_notes, |el| el.child(div().absolute().right(px(6.)).top(px(5.)).size(px(6.)).rounded_full().bg(p.accent)))
            .when(!busy, |el| el.on_click(cx.listener(|this, _, _, cx| this.show_sheet(Sheet::Notes, cx))))
    }

    fn open_note(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.writable(cx) || self.editing(cx) || self.saving.is_some() {
            return;
        }
        let Some(board) = self.store.read(cx).board.as_ref() else { return };
        let Some(note) = board.notes.iter().find(|note| note.key == key) else { return };
        let tab = doc_tab(note, board);
        if tab == Tab::Screenplay {
            if !board.episodes.iter().any(|ep| ep.key == note.episode) {
                return;
            }
            self.docs.episode = Some(note.episode.clone());
        }
        self.select_tab(tab, cx);
        self.docs.jump = Some(Jump::Note(key.to_owned()));
    }

    fn process_notes(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let store = self.store.read(cx);
        if !self.writable(cx) || store.busy_notes(&project) || self.docs.sheet != Some(Sheet::Notes) {
            return;
        }
        let Some(board) = &store.board else { return };
        let notes = board
            .notes
            .iter()
            .filter(|note| key.map_or_else(|| !store.delivered_note(&project, &note.key), |key| note.key == key))
            .collect::<Vec<_>>();
        if notes.is_empty() {
            return;
        }
        let send = key.is_none();
        let text = send.then(|| message(&notes, &board.episodes));
        let keys = notes.iter().map(|note| note.key.clone()).collect();
        let task = self.store.update(cx, |store, cx| store.remove_script_notes(project.clone(), keys, text, cx));
        cx.spawn(async move |this, cx| {
            if task.await && send {
                let _ = this.update(cx, |this, cx| {
                    if this.project.as_ref() == Some(&project) && this.docs.sheet == Some(Sheet::Notes) {
                        this.clear_script_popups();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn notes_popup(&self, board: &Workspace, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.docs.sheet != Some(Sheet::Notes) || !self.writable(cx) {
            return None;
        }
        let store = self.store.read(cx);
        let busy = store.busy_notes(&board.project.key);
        let mut list = div().id("script-note-list").v_flex().min_h_0().max_h(px(310.)).overflow_y_scroll();
        let mut pending = false;
        for (i, note) in board.notes.iter().enumerate() {
            let sent = store.delivered_note(&board.project.key, &note.key);
            pending |= !sent;
            let key = note.key.clone();
            let remove = key.clone();
            let text = div()
                .id(("script-note-jump", i))
                .min_w_0()
                .flex_1()
                .v_flex()
                .gap(px(4.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.open_note(&key, cx)))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .t_caption()
                        .text_color(p.tertiary)
                        .when(sent, |line| line.child(icon("check", 14, p.accent)))
                        .child(location(note, &board.episodes)),
                )
                .child(
                    div()
                        .t_caption()
                        .text_color(p.tertiary)
                        .line_clamp(2)
                        .child(t_with("agent.workspace.quote", &[("text", note.quote.clone())])),
                )
                .child(div().t_body().text_color(p.primary).child(note.note.clone()));
            list = list.child(
                div()
                    .h_flex()
                    .items_start()
                    .flex_none()
                    .px(px(8.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .hover(move |s| s.bg(p.alpha1))
                    .child(text)
                    .child(
                        div()
                            .id(("remove-script-note", i))
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .child(icon("delete", 16, p.tertiary))
                            .tooltip(|window, cx| Tooltip::new(t("agent.notes.remove")).build(window, cx))
                            .when(!busy, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(p.alpha2))
                                    .on_click(cx.listener(move |this, _, _, cx| this.process_notes(Some(&remove), cx)))
                            }),
                    ),
            );
        }
        let popup = div()
            .absolute()
            .top(px(52.))
            .right(px(88.))
            .w(px(360.))
            .p(px(12.))
            .v_flex()
            .gap(px(8.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.clear_script_popups();
                cx.notify();
            }))
            .child(
                div().px(px(4.)).t_body().font_weight(MEDIUM).text_color(p.primary).child(count("agent.notes.heading", board.notes.len())),
            )
            .when(board.notes.is_empty(), |el| el.child(div().px(px(4.)).t_caption().text_color(p.tertiary).child(t("agent.notes.empty"))))
            .when(!board.notes.is_empty(), |el| {
                el.child(list).child(
                    button::primary("script-notes-send", t("agent.notes.send"))
                        .disabled(busy || !pending)
                        .fill()
                        .on_click(cx.listener(|this, _, _, cx| this.process_notes(None, cx))),
                )
            });
        Some(deferred(popup).with_priority(2).into_any_element())
    }
}
