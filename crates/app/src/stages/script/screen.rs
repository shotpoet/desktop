//! 剧本文档与分集导航，阅读状态按项目隔离

use gpui_kit::component::input::{Input, InputState};
use shotpoet_core::agent::Workspace;

use super::marks::Jump;
use super::screenplay::{Analysis, parse_duration};
use super::storyboard::{duration_label, episode_tag};
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sheet {
    Notes,
    Target,
    Scenes,
    Roles,
}

#[derive(Default)]
pub(super) struct Documents {
    pub initialized: bool,
    document: Option<(Tab, Option<String>, Option<i64>)>,
    pub base: i64,
    pub episode: Option<String>,
    pub previous: Option<Tab>,
    pub role: Option<String>,
    pub highlight: Option<String>,
    pub jump: Option<Jump>,
    pub sheet: Option<Sheet>,
    pub preview_request: Option<i64>,
    target: Option<Entity<InputState>>,
    target_busy: bool,
}

pub(super) fn heading(episode: &Episode) -> String {
    let tag = episode_tag(episode.number);
    if episode.title.trim().is_empty() { tag } else { format!("{tag} · {}", episode.title) }
}

pub(super) fn count(key: &str, value: usize) -> String {
    t_with(key, &[("count", value.to_string())])
}

pub(super) fn chip(id: impl Into<ElementId>, name: String, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .flex_none()
        .h(px(28.))
        .gap(px(4.))
        .px(px(8.))
        .items_center()
        .rounded(px(9.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.alpha1).text_color(p.primary))
        .t_caption()
        .text_color(if active { p.accent } else { p.secondary })
        .when(active, |el| el.bg(p.alpha1))
        .child(name)
}

impl ScriptStage {
    pub(super) fn permitted(&self, cx: &App) -> bool {
        self.project.as_deref().is_some_and(|project| self.store.read(cx).script_writable(project))
    }

    pub(super) fn writable(&self, cx: &App) -> bool {
        self.preview.is_none() && !self.restoring && self.permitted(cx)
    }

    pub(super) fn clear_script_popups(&mut self) {
        self.docs.sheet = None;
        self.docs.target = None;
        self.asking = None;
        self.note = None;
    }

    pub(super) fn show_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.history = History::Closed;
        self.clear_script_popups();
        self.docs.sheet = Some(sheet);
        cx.notify();
    }

    pub(super) fn sync_document(&mut self, board: &Workspace, episodes: &[Episode], cx: &mut Context<Self>) {
        let writable = self.writable(cx);
        let editing = self.editing(cx);
        if !writable && !matches!(self.docs.sheet, Some(Sheet::Scenes | Sheet::Roles)) {
            self.clear_script_popups();
        }
        if !editing && self.saving.is_none() {
            let latest = episodes.iter().rev().find(|episode| !episode.screenplay.trim().is_empty());
            let empty = board.script.as_ref().is_none_or(|script| script.body.trim().is_empty() && script.worldview.trim().is_empty());
            if !self.docs.initialized && self.preview.is_none() {
                if latest.is_some() && (episodes.len() == 1 || empty) {
                    self.tab = Tab::Screenplay;
                } else if board.script.as_ref().is_some_and(|s| s.body.trim().is_empty() && !s.worldview.trim().is_empty()) {
                    self.tab = Tab::Worldview;
                }
                self.docs.initialized = latest.is_some() || !empty;
            }
            if !episodes.iter().any(|ep| self.docs.episode.as_ref() == Some(&ep.key)) {
                self.docs.episode = latest.or_else(|| episodes.first()).map(|ep| ep.key.clone());
                self.docs.highlight = None;
                self.docs.jump = None;
                if self.docs.sheet == Some(Sheet::Target) || self.note.is_some() {
                    self.clear_script_popups();
                }
            }
            self.docs.base = board.project.script_version;
        }
        let Some(editor) = self.editor(self.tab).cloned() else {
            self.docs.document = None;
            return;
        };
        let episode = if self.tab == Tab::Screenplay { self.docs.episode.clone() } else { None };
        let document = (self.tab, episode, self.preview.as_ref().map(|version| version.number));
        let changed = self.docs.document.as_ref() != Some(&document);
        self.docs.document = Some(document);
        let shown = match self.tab {
            Tab::Story => self.preview.as_ref().map(|v| v.body.as_str()).or_else(|| board.script.as_ref().map(|s| s.body.as_str())),
            Tab::Worldview => {
                self.preview.as_ref().map(|v| v.worldview.as_str()).or_else(|| board.script.as_ref().map(|s| s.worldview.as_str()))
            }
            Tab::Screenplay => episodes.iter().find(|ep| self.docs.episode.as_ref() == Some(&ep.key)).map(|ep| ep.screenplay.as_str()),
            _ => None,
        };
        let locked = !writable || self.saving.is_some() || self.tab == Tab::Screenplay && shown.is_none();
        let shown = shown.unwrap_or_default();
        let jump = self.docs.jump.take();
        let notes = if writable { self.document_notes(board) } else { Vec::new() };
        editor.update(cx, |editor, cx| {
            editor.locked = locked;
            if editor.editable && !writable {
                editor.stop(cx);
                editor.load(shown, cx);
            }
            if !editor.editable && self.saving.is_none() {
                if changed || editor.loaded != shown {
                    editor.load(shown, cx);
                }
                editor.annotate(&notes, self.docs.highlight.as_deref(), jump.as_ref(), cx);
            }
        });
    }

    pub(super) fn tabs(&self, episodes: &[Episode], p: Palette, editing: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut row = div()
            .id("script-document-tabs")
            .h_flex()
            .min_w_0()
            .overflow_x_scroll()
            .gap(px(16.))
            .items_start()
            .when(!editing, |el| el.flex_1());
        let entries = Tab::ALL
            .into_iter()
            .map(|tab| (tab, None, t(tab.key())))
            .chain(episodes.iter().map(|ep| (Tab::Screenplay, Some(ep.key.clone()), episode_tag(ep.number))));
        for (i, (tab, key, text)) in entries.enumerate() {
            let active = self.tab == tab && (tab != Tab::Screenplay || key == self.docs.episode);
            if editing && !active {
                continue;
            }
            row = row.child(
                div()
                    .id(("script-tab", i))
                    .relative()
                    .h(px(26.))
                    .flex_none()
                    .flex()
                    .items_start()
                    .t_body()
                    .when(active, |el| el.font_weight(FontWeight::BOLD).text_color(p.accent))
                    .when(!active, |el| el.text_color(p.secondary).hover(move |s| s.text_color(p.primary)))
                    .when(!editing && self.saving.is_none(), |el| {
                        el.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if this.editing(cx) || this.saving.is_some() || this.restoring {
                                return;
                            }
                            if let Some(key) = &key {
                                this.docs.episode = Some(key.clone());
                            }
                            this.select_tab(tab, cx);
                        }))
                    })
                    .child(text)
                    .child(div().absolute().left_0().right_0().bottom_0().h(px(2.)).bg(p.accent).opacity(if active { 1. } else { 0. })),
            );
        }
        row
    }

    pub(super) fn episode_header(&self, episode: &Episode, analysis: &Analysis, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut line = div()
            .h_flex()
            .items_center()
            .min_w_0()
            .h(px(36.))
            .gap(px(8.))
            .child(div().min_w_0().flex_1().t_body().font_weight(MEDIUM).text_color(p.primary).truncate().child(heading(episode)));
        let mut body = div().v_flex().py(px(8.)).gap(px(4.)).border_t_1().border_color(p.alpha2);
        if self.preview.is_some() {
            return body.child(line);
        }
        if episode.screenplay.trim().is_empty() {
            return body.child(line).children(self.review_nav(p, cx));
        }
        let target = episode.target_seconds as f64;
        let seconds = analysis.seconds.round();
        let delta = if target > 0. { (seconds - target) / target } else { 0. };
        let warning = delta.abs() > 0.15;
        let estimate = t_with("agent.script.estimate", &[("duration", duration_label(seconds))]);
        let tip = t_with(
            if delta < 0. { "agent.script.fit.short" } else { "agent.script.fit.long" },
            &[("percent", format!("{:.0}", delta.abs() * 100.))],
        );
        line = line.child(
            div()
                .id("episode-estimate")
                .t_caption()
                .tabular()
                .text_color(if warning { p.warning } else { p.tertiary })
                .child(estimate)
                .when(warning, |el| el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))),
        );
        if self.writable(cx) || target > 0. {
            let title = if target > 0. {
                t_with("agent.script.target", &[("duration", duration_label(target))])
            } else {
                t("agent.script.setTarget")
            };
            line = if self.writable(cx) {
                let key = episode.key.clone();
                line.child(
                    chip("script-target", title, self.docs.sheet == Some(Sheet::Target), p)
                        .on_click(cx.listener(move |this, _, window, cx| this.edit_target(&key, window, cx))),
                )
            } else {
                line.child(div().t_caption().text_color(p.secondary).child(title))
            };
        }
        body = body.child(line);
        let nav = self.review_nav(p, cx);
        if analysis.lines > 0 || !analysis.scenes.is_empty() || nav.is_some() {
            body = body.child(
                div()
                    .h_flex()
                    .gap(px(4.))
                    .items_center()
                    .when(!analysis.scenes.is_empty(), |row| {
                        row.child(
                            chip("screen-scenes", count("agent.script.scenes", analysis.scenes.len()), false, p)
                                .child(icon("chevron-down", 12, p.tertiary))
                                .on_click(cx.listener(|this, _, _, cx| this.show_sheet(Sheet::Scenes, cx))),
                        )
                    })
                    .when(analysis.lines > 0, |row| {
                        let active = analysis.roles.iter().find(|role| Some(&role.name) == self.docs.highlight.as_ref());
                        let title = active.map_or_else(
                            || count("agent.script.lines", analysis.lines),
                            |role| t_with("agent.script.speakerLines", &[("name", role.title()), ("count", role.lines.len().to_string())]),
                        );
                        row.child(
                            chip("screen-roles", title, active.is_some(), p)
                                .child(icon("chevron-down", 12, p.tertiary))
                                .on_click(cx.listener(|this, _, _, cx| this.show_sheet(Sheet::Roles, cx))),
                        )
                    })
                    .children(nav),
            );
        }
        body
    }

    fn edit_target(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable(cx) || self.docs.target_busy || self.docs.episode.as_deref() != Some(key) {
            return;
        }
        let Some(seconds) =
            self.store.read(cx).board.as_ref().and_then(|b| b.episodes.iter().find(|ep| ep.key == key)).map(|ep| ep.target_seconds)
        else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("agent.script.targetPlaceholder")));
        input.update(cx, |state, cx| {
            if seconds > 0 {
                state.set_value(format!("{}:{:02}", seconds / 60, seconds % 60), window, cx);
            }
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if this.docs.target.as_ref().is_none_or(|current| current.entity_id() != input.entity_id()) {
                return;
            }
            match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.submit_target(false, cx),
                _ => {}
            }
        })
        .detach();
        self.show_sheet(Sheet::Target, cx);
        self.docs.target = Some(input);
    }

    fn submit_target(&mut self, clear: bool, cx: &mut Context<Self>) {
        if !self.writable(cx) || self.docs.target_busy || self.docs.sheet != Some(Sheet::Target) {
            return;
        }
        let Some(input) = self.docs.target.clone() else { return };
        let Some(seconds) = (if clear { Some(0) } else { parse_duration(&input.read(cx).value()).filter(|n| *n > 0) }) else { return };
        let (Some(key), Some(project)) = (self.docs.episode.clone(), self.project.clone()) else { return };
        self.docs.target_busy = true;
        let task = self.store.update(cx, |store, cx| store.set_script_target(project.clone(), key, seconds, cx));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref() != Some(&project) {
                    return;
                }
                this.docs.target_busy = false;
                if let Err(error) = result {
                    this.notify_failure(failure_text(&error, "agent.script.targetFailed"), cx);
                } else if this.docs.target.as_ref() == Some(&input) {
                    this.clear_script_popups();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn screen_popup(&self, data: &Analysis, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.docs.sheet?;
        if sheet == Sheet::Notes || self.tab != Tab::Screenplay {
            return None;
        }
        let popup = div().absolute().rounded(px(16.)).bg(p.surface).shadow(p.popover()).occlude().on_mouse_down_out(cx.listener(
            |this, _, _, cx| {
                this.clear_script_popups();
                cx.notify();
            },
        ));
        if sheet == Sheet::Target {
            let input = self.docs.target.as_ref()?;
            let has_target =
                self.store.read(cx).board.as_ref().is_some_and(|board| {
                    board.episodes.iter().any(|ep| self.docs.episode.as_ref() == Some(&ep.key) && ep.target_seconds > 0)
                });
            let busy = self.docs.target_busy;
            let invalid = parse_duration(&input.read(cx).value()).is_none_or(|sec| sec == 0);
            let popup = popup
                .top(px(148.))
                .right(px(48.))
                .w(px(240.))
                .v_flex()
                .gap(px(8.))
                .p(px(12.))
                .child(div().t_caption().font_weight(MEDIUM).text_color(p.primary).child(t("agent.script.targetTitle")))
                .child(Input::new(input).disabled(busy))
                .child(
                    div()
                        .h_flex()
                        .justify_end()
                        .gap(px(6.))
                        .when(has_target, |r| {
                            r.child(
                                button::outline("script-clear-target", t("agent.script.clearTarget"))
                                    .small()
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.submit_target(true, cx))),
                            )
                        })
                        .child(
                            button::primary("script-save-target", t("agent.script.saveTarget"))
                                .small()
                                .disabled(busy || invalid)
                                .on_click(cx.listener(|this, _, _, cx| this.submit_target(false, cx))),
                        ),
                );
            return Some(deferred(popup).with_priority(2).into_any_element());
        }
        let mut list = div().id("script-overview-menu").v_flex().p(px(6.)).max_h(px(292.)).overflow_y_scroll();
        let row = |i: usize, title: String, value: String, selected: bool| {
            div()
                .id(("script-overview-entry", i))
                .h_flex()
                .h(px(34.))
                .flex_none()
                .items_center()
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.alpha1))
                .child(div().flex_1().t_body().truncate().text_color(if selected { p.accent } else { p.primary }).child(title))
                .child(div().flex_none().t_caption().tabular().text_color(p.tertiary).child(value))
        };
        if sheet == Sheet::Scenes {
            for (i, scene) in data.scenes.iter().enumerate() {
                let name = scene.heading.clone();
                list =
                    list.child(row(i, name.clone(), duration_label(scene.seconds), false).on_click(cx.listener(move |this, _, _, cx| {
                        this.docs.jump = Some(Jump::Scene(name.clone()));
                        this.clear_script_popups();
                        cx.notify();
                    })));
            }
        } else {
            let all = (None, t("agent.script.allLines"), String::new(), None);
            let roles = data.roles.iter().map(|role| {
                let title = t_with("agent.script.speakerLines", &[("name", role.title()), ("count", role.lines.len().to_string())]);
                let time = if role.voice_over > 0 {
                    format!("{} · {}", count("agent.script.voiceOver", role.voice_over), duration_label(role.seconds))
                } else {
                    duration_label(role.seconds)
                };
                (Some(role.name.clone()), title, time, role.lines.first().cloned())
            });
            for (i, (key, title, seconds, line)) in std::iter::once(all).chain(roles).enumerate() {
                list = list.child(row(i, title, seconds, self.docs.highlight == key).on_click(cx.listener(move |this, _, _, cx| {
                    if this.docs.highlight == key {
                        this.docs.highlight = None;
                    } else {
                        this.docs.highlight = key.clone();
                        this.docs.jump = line.clone().map(Jump::Line);
                    }
                    this.clear_script_popups();
                    cx.notify();
                })));
            }
        }
        Some(deferred(popup.top(px(180.)).left(px(48.)).w(px(320.)).child(list)).with_priority(2).into_any_element())
    }
}
