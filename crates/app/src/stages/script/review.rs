//! 已确认版本的对照与分场剧本检查，不写入编辑文档和撤销记录

mod diff;
mod scan;

use std::hash::{DefaultHasher, Hash, Hasher};

use super::doc::Pos;
use super::screen::count;
use super::screenplay::Analysis;
use super::*;
pub(super) use scan::{Issue, Scan};
use shotpoet_core::agent::Workspace;

#[derive(Default)]
pub(super) struct Review {
    enabled: bool,
    confirmed: i64,
    request: Option<Task<()>>,
    baseline: Option<Preview>,
    source: Option<u64>,
    scan: Rc<Scan>,
    issue: usize,
    change: Option<usize>,
}

impl ScriptStage {
    fn fetch_baseline(&mut self, cx: &mut Context<Self>) {
        let number = self.review.confirmed;
        if !self.review.enabled || number <= 0 || self.review.request.is_some() || self.review.baseline.is_some() {
            return;
        }
        let Some(project) = self.project.clone() else { return };
        let store = self.store.read(cx);
        if !store.agent_available() || store.project.as_ref() != Some(&project) || store.canvas_board.is_some() {
            return;
        }
        let task = self.store.update(cx, |store, cx| store.script_version(number, cx));
        self.review.request = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref() != Some(&project) || this.review.confirmed != number {
                    return;
                }
                this.review.request = None;
                let store = this.store.read(cx);
                if !this.review.enabled
                    || !store.agent_available()
                    || !store
                        .board
                        .as_ref()
                        .is_some_and(|board| board.project.key == project && board.project.script_confirmed_version == number)
                {
                    return;
                }
                match result {
                    Ok(detail) if detail.number == number => this.review.baseline = Some(Preview::from(detail)),
                    other => {
                        this.review.enabled = false;
                        let message = other.err().map_or_else(
                            || t("agent.script.loadVersionFailed"),
                            |error| failure_text(&error, "agent.script.loadVersionFailed"),
                        );
                        this.notify_failure(message, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        if self.preview.is_some() || self.editor(self.tab).is_none() || self.review.confirmed <= 0 || self.editing(cx) {
            return;
        }
        self.history = History::Closed;
        self.clear_script_popups();
        self.review.enabled = !self.review.enabled;
        if !self.review.enabled {
            self.review.request = None;
        }
        cx.notify();
    }

    pub(super) fn sync_review(&mut self, board: &Workspace, data: &Analysis, cx: &mut Context<Self>) {
        let confirmed = board.project.script_confirmed_version;
        if self.review.confirmed != confirmed {
            self.review.request = None;
            self.review.baseline = None;
            self.review.confirmed = confirmed;
            self.review.enabled &= confirmed > 0;
        }
        let Some(editor) = self.editor(self.tab).cloned() else { return };
        if self.editing(cx) || self.saving.is_some() {
            return;
        }
        if self.preview.is_none() {
            self.fetch_baseline(cx);
        }
        let baseline = self.review.baseline.as_ref().filter(|_| self.review.enabled && self.preview.is_none());
        let mut source = DefaultHasher::new();
        self.tab.key().hash(&mut source);
        self.docs.episode.hash(&mut source);
        self.preview.as_ref().map(|v| v.number).hash(&mut source);
        baseline.map(|v| v.number).hash(&mut source);
        crate::i18n::language().hash(&mut source);
        let view = editor.read(cx);
        view.loaded.hash(&mut source);
        if self.tab == Tab::Screenplay {
            for actor in board.assets.iter().filter(|asset| asset.kind == "character") {
                actor.name.hash(&mut source);
            }
            for shot in board.shots.iter().filter(|shot| Some(&shot.episode) == self.docs.episode.as_ref()) {
                (&shot.key, &shot.prompt, &shot.scene, &shot.status, shot.seconds.to_bits(), shot.scene_stale).hash(&mut source);
            }
        }
        let source = source.finish();
        if self.review.source == Some(source) {
            return;
        }
        let mut scan = Scan::default();
        if let Some(preview) = baseline {
            let text = match self.tab {
                Tab::Story => preview.body.as_str(),
                Tab::Worldview => preview.worldview.as_str(),
                Tab::Screenplay => {
                    preview.episodes.iter().find(|ep| self.docs.episode.as_ref() == Some(&ep.key)).map_or("", |ep| ep.screenplay.as_str())
                }
                _ => "",
            };
            scan.changes = diff::compare(&view.model.doc, text);
        }
        if self.tab == Tab::Screenplay
            && self.preview.is_none()
            && let Some(episode) = &self.docs.episode
        {
            scan.screenplay(&view.model.doc, board, episode, data);
        }
        self.review.scan = Rc::new(scan);
        self.review.source = Some(source);
        self.review.change = None;
        self.review.issue = 0;
        editor.update(cx, |editor, cx| {
            editor.review = self.review.scan.clone();
            cx.notify();
        });
    }

    pub(super) fn compare_button(&self, p: Palette, busy: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let none = self.review.confirmed <= 0;
        let disabled = busy || none || self.editor(self.tab).is_none();
        let title = t(if none {
            "agent.script.changes.none"
        } else if self.review.enabled {
            "agent.script.changes.hide"
        } else {
            "agent.script.changes.show"
        });
        Self::head_button("script-review", "eye", title, disabled, p)
            .when(self.review.enabled && !disabled, |el| el.bg(p.alpha1))
            .when(!disabled, |el| el.on_click(cx.listener(|this, _, _, cx| this.toggle_compare(cx))))
    }

    fn go_to_mark(&mut self, at: Pos, cx: &mut Context<Self>) {
        if self.preview.is_some() || self.editing(cx) || self.saving.is_some() {
            return;
        }
        self.clear_script_popups();
        if let Some(editor) = self.editor(self.tab) {
            editor.update(cx, |editor, cx| editor.locate_mark(at, cx));
        }
        cx.notify();
    }

    fn next_issue(&mut self, cx: &mut Context<Self>) {
        let issues = &self.review.scan.issues;
        let Some(issue) = issues.get(self.review.issue) else { return };
        self.review.issue = (self.review.issue + 1) % issues.len();
        self.go_to_mark(issue.at, cx);
    }

    fn step_change(&mut self, next: bool, cx: &mut Context<Self>) {
        let stops = &self.review.scan.changes.stops;
        let n = stops.len();
        if n == 0 {
            return;
        }
        let i = if next { self.review.change.map_or(0, |i| (i + 1) % n) } else { self.review.change.map_or(n - 1, |i| (i + n - 1) % n) };
        self.review.change = Some(i);
        self.go_to_mark(Pos { block: stops[i], off: 0 }, cx);
    }

    pub(super) fn review_nav(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if self.preview.is_some() || self.editor(self.tab).is_none() || self.editing(cx) || self.saving.is_some() {
            return None;
        }
        let issues = &self.review.scan.issues;
        if issues.is_empty() && !self.review.enabled {
            return None;
        }
        let mut row = div().h_flex().items_center().gap(px(6.)).t_caption().flex_none();
        if let Some(issue) = issues.get(self.review.issue) {
            let tip = issue.message.clone();
            row = row.child(
                div()
                    .id("screen-next-issue")
                    .h(px(28.))
                    .h_flex()
                    .items_center()
                    .px(px(8.))
                    .rounded(px(9.))
                    .text_color(p.warning)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.alpha1))
                    .tooltip(move |win, cx| Tooltip::new(tip.clone()).build(win, cx))
                    .child(count("agent.script.issueCount", issues.len()))
                    .on_click(cx.listener(|this, _, _, cx| this.next_issue(cx))),
            );
        }
        if self.review.enabled {
            let n = self.review.scan.changes.stops.len();
            if self.review.request.is_some() || n == 0 {
                let key = if self.review.request.is_some() { "agent.script.loading" } else { "agent.script.changes.empty" };
                row = row.child(div().text_color(p.tertiary).child(t(key)));
            } else {
                let text = match self.review.change {
                    Some(i) => t_with("agent.script.changes.position", &[("index", (i + 1).to_string()), ("count", n.to_string())]),
                    None => count("agent.script.changes.count", n),
                };
                row = row.child(div().tabular().text_color(p.accent).child(text));
                for (id, glyph, key, next) in [
                    ("prior-change", "chevron-left", "agent.script.changes.previous", false),
                    ("next-change", "chevron-right", "agent.script.changes.next", true),
                ] {
                    row = row.child(
                        div()
                            .id(id)
                            .size(px(24.))
                            .rounded(px(8.))
                            .h_flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.alpha1))
                            .child(icon(glyph, 16, p.secondary))
                            .tooltip(move |window, cx| Tooltip::new(t(key)).build(window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| this.step_change(next, cx))),
                    );
                }
            }
        }
        Some(row)
    }
}

impl ScriptStage {
    pub(super) fn open_scene_shot(&self, key: &str, cx: &mut Context<Self>) {
        if self.tab != Tab::Screenplay
            || self.preview.is_some()
            || self.editing(cx)
            || self.saving.is_some()
            || self.asking.is_some()
            || self.note.is_some()
            || self.screenplay.read(cx).unsaved
            || self.docs.sheet.is_some()
        {
            return;
        }
        let store = self.store.read(cx);
        if !store.agent_available() || store.agent_exit_pending() || store.project != self.project || store.canvas_board.is_some() {
            return;
        }
        if let Some(board) = &store.board
            && Some(&board.project.key) == self.project.as_ref()
            && board
                .shots
                .iter()
                .any(|shot| shot.key == key && shot.status != "skipped" && Some(&shot.episode) == self.docs.episode.as_ref())
        {
            cx.emit(crate::stages::StageEvent::LocateShot(key.to_owned()));
        }
    }
}
