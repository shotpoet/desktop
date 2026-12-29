//! 草稿只保留在当前画布内。回复和编辑分别记录，编辑始终携带开始时的正文

use super::*;

pub(super) struct Edit {
    pub key: String,
    pub base: String,
    pub input: Entity<TextareaState>,
}

#[derive(Clone, PartialEq)]
pub(super) struct ReplyTarget {
    pub(super) spot: Spot,
    text: String,
    resolved: bool,
}

impl ReplyTarget {
    pub(super) fn new(root: &Comment) -> Self {
        Self { spot: root.spot.clone(), text: root.text.clone(), resolved: root.resolved }
    }

    pub(super) fn matches(&self, root: &Comment) -> bool {
        self.spot == root.spot && self.text == root.text && self.resolved == root.resolved
    }
}

#[derive(Clone)]
pub(super) struct Draft {
    spot: Spot,
    parent: Option<String>,
    original: Option<(String, String)>,
    reply_to: Option<ReplyTarget>,
    input: Entity<TextareaState>,
}

impl Draft {
    fn matches_submission(&self, change: &Discussion, cx: &App) -> bool {
        if self.input.read(cx).is_composing() {
            return false;
        }
        let text = self.input.read(cx).value();
        match change {
            Discussion::Post(spot, body) => self.parent.is_none() && self.spot == *spot && text.trim() == body,
            Discussion::Reply(key, body) => self.original.is_none() && self.parent.as_ref() == Some(key) && text.trim() == body,
            Discussion::Edit(key, body) => self.original.as_ref().is_some_and(|(target, _)| key == target) && text.trim() == body,
            _ => false,
        }
    }

    pub(super) fn belongs_to(&self, thread: &Thread, include_reply: bool) -> bool {
        (include_reply && self.input == thread.input) || thread.editing.as_ref().is_some_and(|edit| edit.input == self.input)
    }
}

impl Comments {
    // 发送期间可继续输入。确认保存后只清除本次提交的内容，续写的编辑以已保存正文为准
    pub(super) fn confirm_draft(&mut self, id: EntityId, change: &Discussion, cx: &App) -> bool {
        self.unconfirmed.remove(&id);
        let draft = self.drafts.iter_mut().find(|draft| draft.input.entity_id() == id);
        if draft.as_ref().is_some_and(|draft| draft.matches_submission(change, cx)) {
            self.forget(id);
            return true;
        }
        if let Discussion::Edit(key, text) = change {
            if let Some((target, base)) = draft.and_then(|draft| draft.original.as_mut())
                && target == key
            {
                base.clone_from(text);
            }
            if let Some(edit) = self.thread.as_mut().and_then(|thread| thread.editing.as_mut())
                && edit.input.entity_id() == id
                && edit.key == *key
            {
                edit.base.clone_from(text);
            }
        } else if let Discussion::Reply(key, _) = change
            && let Some(target) = draft.filter(|draft| draft.parent.as_ref() == Some(key)).and_then(|draft| draft.reply_to.as_mut())
        {
            // 回复会重新打开已解决的讨论
            target.resolved = false;
        }
        false
    }

    pub(super) fn reply_changed(&self, thread: &Thread, root: &Comment) -> Option<&ReplyTarget> {
        self.drafts.iter().find(|draft| draft.input == thread.input)?.reply_to.as_ref().filter(|base| !base.matches(root))
    }

    pub(super) fn forget(&mut self, id: EntityId) {
        self.unconfirmed.remove(&id);
        self.drafts.retain(|draft| draft.input.entity_id() != id);
        if self.drafts.is_empty() && self.listing == Some(Tab::Drafts) {
            self.listing = Some(Tab::Open);
        }
    }

    pub(super) fn remember(&mut self, input: &Entity<TextareaState>, reviewed: Option<&ReplyTarget>, cx: &App) {
        let Some(thread) = &mut self.thread else { return };
        let edit = thread.editing.as_ref().filter(|edit| input == &edit.input);
        if edit.is_none() && input != &thread.input {
            return;
        }
        thread.close_on_save = false;
        let value = input.read(cx).value();
        let in_flight = self.sending == Some(input.entity_id()) || self.unconfirmed.contains_key(&input.entity_id());
        if value.trim().is_empty() || (!in_flight && edit.is_some_and(|edit| edit.base == value.trim())) {
            self.forget(input.entity_id());
            return;
        }
        // 续写和切换讨论时保留开始回复时的位置、正文与解决状态
        let existing = self.drafts.iter().position(|entry| entry.input == *input).map(|index| self.drafts.remove(index));
        let reply_to = if let Some(key) = &thread.parent
            && edit.is_none()
        {
            reviewed
                .cloned()
                .or_else(|| existing.and_then(|draft| draft.reply_to))
                .or_else(|| self.items.iter().find(|item| item.key == *key).map(ReplyTarget::new))
        } else {
            None
        };
        let draft = Draft {
            spot: thread.spot.clone(),
            parent: thread.parent.clone(),
            original: edit.map(|edit| (edit.key.clone(), edit.base.clone())),
            reply_to,
            input: input.clone(),
        };
        self.drafts.push(draft);
    }

    pub(super) fn finish_edit(&mut self, window: &mut Window, cx: &mut Context<Canvas>) {
        let Some(thread) = &mut self.thread else { return };
        let Some(edit) = thread.editing.take() else { return };
        if edit.input.read(cx).focus_handle(cx).is_focused(window) {
            thread.input.update(cx, |editor, cx| editor.focus(window, cx));
        }
        self.forget(edit.input.entity_id());
        cx.notify();
    }
}

impl Canvas {
    pub(in crate::canvas) fn comment_draft_texts(&self, cx: &App) -> Vec<String> {
        self.room.comments.drafts.iter().map(|draft| draft.input.read(cx).value().to_string()).collect()
    }

    pub(super) fn open_thread(
        &mut self,
        spot: Spot,
        parent: Option<String>,
        edit: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let state = &mut self.room.comments;
        state.listing = None;
        let relocate = state.relocate.take();
        let existing = state.drafts.iter().find(|draft| {
            if parent.is_some() { draft.parent == parent && draft.original.is_none() } else { Some(draft.input.entity_id()) == relocate }
        });
        let label = if parent.is_some() { "canvas.comments.reply" } else { "canvas.comments.placeholder" };
        let input = if let Some(draft) = existing {
            let input = draft.input.clone();
            input.update(cx, |editor, cx| {
                editor.set_placeholder(t(label), window, cx);
                editor.focus(window, cx);
            });
            input
        } else {
            Self::comment_input(label, None, window, cx)
        };
        let height = Rc::new(Cell::new(if parent.is_some() { 180. } else { 72. }));
        let mut thread = Thread {
            window: window.window_handle(),
            spot,
            parent,
            editing: None,
            input: input.clone(),
            scroll: ScrollHandle::new(),
            sent_reply: false,
            check_read: false,
            read_when_active: false,
            close_on_save: false,
            height,
        };
        if edit.is_none() {
            if let Some(key) = &thread.parent
                && let Some(unread) = state.unread.get(key)
                && let Some(root) = state.items.iter().find(|item| item.key == *key)
            {
                thread.reveal_unread(root, unread);
                thread.check_read = true;
            } else {
                thread.scroll.scroll_to_bottom();
            }
        }
        state.thread = Some(thread);
        if relocate.is_some() {
            state.remember(&input, None, cx);
        }
        if let Some(key) = edit {
            self.start_edit(key, window, cx);
        }
        cx.notify();
    }

    pub(super) fn start_edit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.room.comments;
        let Some(thread) = &mut state.thread else { return };
        let Some(root) = state.items.iter().find(|entry| thread.parent.as_ref() == Some(&entry.key)) else { return };
        let Some((index, item)) =
            std::iter::once(root).chain(&root.replies).enumerate().find(|(_, entry)| entry.key == key && entry.mine && entry.deletable)
        else {
            return;
        };
        let restored = state.drafts.iter().find_map(|draft| {
            let (id, base) = draft.original.as_ref()?;
            (id == key).then(|| (base.clone(), draft.input.clone()))
        });
        let (base, input) = if let Some((base, input)) = restored {
            input.update(cx, |editor, cx| editor.focus(window, cx));
            (base, input)
        } else {
            (item.text.clone(), Self::comment_input("canvas.comments.edit", Some(item.text.clone()), window, cx))
        };
        thread.editing = Some(Edit { key: item.key.clone(), base, input });
        thread.scroll.scroll_to_top_of_item(index);
        cx.notify();
    }

    pub(super) fn center_comment(&mut self, spot: &Spot, cx: &mut Context<Self>) {
        if let Some((x, y)) = self.locate_comment(spot) {
            let center = self.center();
            self.camera.0 += center.0 - x;
            self.camera.1 += center.1 - y;
            self.viewport_changed(cx);
        }
    }

    pub(super) fn locate_thread(&mut self, review: bool, cx: &mut Context<Self>) {
        let Some(thread) = &self.room.comments.thread else { return };
        let spot = thread.spot.clone();
        if review {
            thread.scroll.scroll_to_top_of_item(0);
        }
        self.center_comment(&spot, cx);
        cx.notify();
    }

    fn draft_spot(&self, draft: &Draft) -> Option<Spot> {
        let Some(parent) = &draft.parent else {
            return (draft.spot.node.is_empty() || self.node(&draft.spot.node).is_some()).then(|| draft.spot.clone());
        };
        let root = self.discussions().find(|item| item.key == *parent)?;
        if let Some((key, _)) = &draft.original
            && !std::iter::once(root).chain(&root.replies).any(|item| item.key == *key && item.mine && item.deletable)
        {
            return None;
        }
        Some(root.spot.clone())
    }

    fn resume_comment(&mut self, id: EntityId, relocate: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.room.comments.sending == Some(id) {
            return;
        }
        let Some(draft) = self.room.comments.drafts.iter().find(|draft| draft.input.entity_id() == id).cloned() else { return };
        let Some(spot) = self.draft_spot(&draft).filter(|_| !relocate) else {
            self.toggle_comments(cx);
            self.room.comments.relocate = Some(id);
            self.focus.focus(window, cx);
            return;
        };
        self.center_comment(&spot, cx);
        if draft.parent.is_none() {
            self.room.comments.relocate = Some(id);
        }
        self.open_thread(spot, draft.parent, draft.original.as_ref().map(|(key, _)| key.as_str()), window, cx);
    }

    pub(super) fn draft_row(&self, draft: &Draft, p: Palette, cx: &Context<Self>) -> AnyElement {
        let id = draft.input.entity_id();
        let spot = self.draft_spot(draft);
        let hidden = spot.as_ref().is_some_and(|spot| !spot.node.is_empty() && !self.boxes.contains_key(&spot.node));
        let can_move = draft.parent.is_none() && spot.is_some() && !self.room.comments.unconfirmed.contains_key(&id);
        let label = if spot.is_none() {
            "canvasComments.relocate"
        } else if draft.original.is_some() {
            "canvas.comments.edit"
        } else if draft.parent.is_some() {
            "canvas.comments.reply"
        } else {
            "canvas.comments.add"
        };
        div()
            .id(("comment-draft", id))
            .h_flex()
            .items_center()
            .p(px(8.))
            .gap(px(8.))
            .rounded(px(12.))
            .hover(move |el| el.bg(p.surface_hover))
            .child(
                div()
                    .id(("comment-resume", id))
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .when_else(
                        self.room.comments.sending == Some(id),
                        |el| el.opacity(0.5),
                        |el| {
                            el.cursor_pointer()
                                .tooltip(tooltip::text(t("canvasInspector.resume")))
                                .on_click(cx.listener(move |this, _, window, cx| this.resume_comment(id, false, window, cx)))
                        },
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().t_caption().truncate().text_color(p.secondary).child(t(label)))
                            .when(hidden, |el| {
                                el.child(
                                    div()
                                        .id(("comment-draft-hidden", id))
                                        .tooltip(tooltip::text(t("canvas.comments.hidden")))
                                        .child(icon("eye-off", 16, p.tertiary)),
                                )
                            }),
                    )
                    .child(div().t_body().truncate().child(draft.input.read(cx).value().trim().to_owned())),
            )
            .when(can_move && self.room.comments.sending != Some(id), |el| {
                el.child(
                    action(("comment-relocate", id), "cursor", "canvasComments.relocate", p)
                        .on_click(cx.listener(move |this, _, window, cx| this.resume_comment(id, true, window, cx))),
                )
            })
            .when(self.room.comments.sending != Some(id), |el| {
                el.child(action(("comment-discard", id), "delete", "canvas.composer.discard", p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.room.comments.forget(id);
                        cx.notify();
                    },
                )))
            })
            .into_any_element()
    }
}
