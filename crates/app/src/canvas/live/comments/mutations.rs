//! 评论写入。核对编辑时的内容，写入结束后只处理发起请求的输入框

use super::*;
use crate::ui::dialog;

#[derive(Clone, PartialEq)]
enum Expected {
    New,
    Root(ReplyTarget),
    Body(String),
    Discussion { target: ReplyTarget, replies: Vec<(String, String)> },
}

fn entry<'a>(items: &'a [Comment], key: &str) -> Option<&'a Comment> {
    items.iter().flat_map(|item| std::iter::once(item).chain(&item.replies)).find(|item| item.key == key)
}

impl Expected {
    fn from_items(change: &Discussion, items: &[Comment]) -> Option<Self> {
        match change {
            Discussion::Post(..) => Some(Self::New),
            Discussion::Reply(key, _) | Discussion::Move(key, _) => {
                let root = items.iter().find(|item| item.key == *key)?;
                Some(Self::Root(ReplyTarget::new(root)))
            }
            Discussion::Edit(key, _) => {
                let item = entry(items, key)?;
                (item.mine && item.deletable).then(|| Self::Body(item.text.clone()))
            }
            Discussion::Delete(key) | Discussion::Resolve(key, _) => {
                let item = entry(items, key)?;
                if matches!(change, Discussion::Delete(_)) && !item.deletable {
                    return None;
                }
                Some(Self::Discussion {
                    target: ReplyTarget::new(item),
                    replies: item.replies.iter().map(|reply| (reply.key.clone(), reply.text.clone())).collect(),
                })
            }
        }
    }
}

/// 只把提交后新增、由本人在同一处发布的内容视为本次结果
#[derive(Clone)]
pub(super) struct Receipt {
    change: Discussion,
    previous: Vec<String>,
}

impl Receipt {
    fn new(change: Discussion, before: &[Comment]) -> Self {
        let items = match &change {
            Discussion::Post(..) => before,
            Discussion::Reply(id, _) => entry(before, id).map_or(&[][..], |root| root.replies.as_slice()),
            _ => &[],
        };
        let previous = items.iter().filter(|item| item.mine).map(|item| item.key.clone()).collect();
        Self { change, previous }
    }

    fn saved(&self, items: &[Comment]) -> bool {
        let added = |item: &Comment| item.mine && !item.key.is_empty() && !self.previous.contains(&item.key);
        match &self.change {
            Discussion::Post(spot, text) => items.iter().any(|item| item.spot == *spot && item.text == *text && added(item)),
            Discussion::Reply(id, text) => {
                entry(items, id).is_some_and(|root| root.replies.iter().any(|item| item.text == *text && added(item)))
            }
            Discussion::Edit(id, text) => entry(items, id).is_some_and(|item| item.mine && item.text == *text),
            Discussion::Move(id, spot) => entry(items, id).is_some_and(|item| item.spot == *spot),
            Discussion::Resolve(id, resolved) => entry(items, id).is_some_and(|item| item.resolved == *resolved),
            Discussion::Delete(id) => entry(items, id).is_none(),
        }
    }

    // 重读列表前，续写使用已确认的正文和解决状态。更晚到达的协作内容优先
    fn apply(&self, expected: &Expected, items: &mut [Comment]) {
        match (&self.change, expected) {
            (Discussion::Edit(id, text), Expected::Body(before)) => {
                let item = items
                    .iter_mut()
                    .find_map(|root| if root.key == *id { Some(root) } else { root.replies.iter_mut().find(|reply| reply.key == *id) });
                if let Some(item) = item
                    && item.mine
                    && item.text == *before
                {
                    item.text.clone_from(text);
                }
            }
            (Discussion::Reply(id, _), Expected::Root(before)) if !self.saved(items) => {
                if let Some(root) = items.iter_mut().find(|root| root.key == *id && before.matches(root)) {
                    root.resolved = false;
                }
            }
            _ => {}
        }
    }
}

enum Outcome {
    Saved(Receipt, Expected),
    Changed,
    Unconfirmed(Receipt, Option<Error>),
}

async fn submit(
    connection: Connection,
    change: Discussion,
    expected: Expected,
    previous: Option<Receipt>,
    continued: bool,
) -> Result<Outcome, Error> {
    let items = connection.comments().await?;
    if let Some(prior) = previous.filter(|prior| (prior.change == change || continued) && prior.saved(&items)) {
        return Ok(Outcome::Saved(prior, expected));
    }
    if Expected::from_items(&change, &items).as_ref() != Some(&expected) {
        return Ok(Outcome::Changed);
    }
    let receipt = Receipt::new(change, &items);
    match connection.discuss(receipt.change.clone()).await {
        Ok(()) => Ok(Outcome::Saved(receipt, expected)),
        Err(Error::Network(_) | Error::Decode(_) | Error::Server(_) | Error::Status { status: 408 | 500.., .. }) => {
            let latest = connection.comments().await;
            if latest.as_ref().is_ok_and(|items| receipt.saved(items)) {
                Ok(Outcome::Saved(receipt, expected))
            } else {
                Ok(Outcome::Unconfirmed(receipt, latest.err()))
            }
        }
        Err(error) => Err(error),
    }
}

impl Canvas {
    pub(super) fn recover_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.room.comments;
        let delivered: Vec<_> =
            state.unconfirmed.extract_if(|id, receipt| Some(*id) != state.sending && receipt.saved(&state.items)).collect();
        if !delivered.is_empty() {
            toast::show(cx, t("canvasComments.saved"), true);
        }
        for (id, receipt) in delivered {
            self.finish_comment(Some(id), &receipt.change, window, cx);
        }
    }

    pub(super) fn finish_comment(&mut self, sent: Option<EntityId>, change: &Discussion, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.room.comments;
        if let Discussion::Reply(key, _) = change
            && let Some(thread) = &mut state.thread
            && thread.parent.as_ref() == Some(key)
            && sent == Some(thread.input.entity_id())
        {
            thread.sent_reply = true;
        }
        if let Some(id) = sent
            && !state.confirm_draft(id, change, window, cx)
        {
            return;
        }
        let Some(thread) = &mut state.thread else { return };
        let input = Some(thread.input.entity_id());
        let posted = input == sent && thread.parent.is_none();
        if posted || (sent.is_none() && thread.close_on_save) {
            if posted {
                state.active = false;
            }
            if thread.focused(window, cx) {
                self.focus.focus(window, cx);
            }
            state.thread = None;
        } else if thread.editing.as_ref().is_some_and(|edit| Some(edit.input.entity_id()) == sent) {
            state.finish_edit(window, cx);
        } else if input == sent {
            thread.input.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
        }
    }

    pub(super) fn submit_comment(
        &mut self,
        input: &Entity<TextareaState>,
        reviewed: Option<&ReplyTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.comment_saving() || self.read_only {
            return;
        }
        let state = &mut self.room.comments;
        let Some(thread) = &state.thread else { return };
        let editor = input.read(cx);
        let text = editor.value().trim().to_owned();
        if text.is_empty() || text.chars().count() > 2000 || editor.is_composing() {
            return;
        }
        let change = if let Some(edit) = &thread.editing
            && input == &edit.input
        {
            let Some(current) = entry(&state.items, &edit.key) else { return };
            if current.text == text {
                state.finish_edit(window, cx);
                return;
            }
            if current.text != edit.base {
                return;
            }
            Discussion::Edit(edit.key.clone(), text)
        } else if input != &thread.input {
            return;
        } else if let Some(key) = &thread.parent {
            let Some(root) = state.items.iter().find(|item| item.key == *key) else { return };
            if reviewed.map_or_else(|| state.reply_changed(thread, root).is_some(), |review| !review.matches(root)) {
                thread.scroll.scroll_to_top_of_item(0);
                cx.notify();
                return;
            }
            Discussion::Reply(key.clone(), text)
        } else {
            Discussion::Post(thread.spot.clone(), text)
        };
        state.remember(input, reviewed, cx);
        self.change_comment(change, window, cx);
    }

    pub(super) fn keep_comment_edit(&mut self, current: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.room.comments;
        let Some(edit) = state.thread.as_mut().and_then(|thread| thread.editing.as_mut()) else { return };
        if state.saving.is_some() || entry(&state.items, &edit.key).is_none_or(|item| item.text != current) {
            return;
        }
        edit.base = current.to_owned();
        let input = edit.input.clone();
        state.remember(&input, None, cx);
        self.submit_comment(&input, None, window, cx);
    }

    pub(super) fn change_comment(&mut self, change: Discussion, window: &Window, cx: &mut Context<Self>) {
        let Some(expected) = Expected::from_items(&change, &self.room.comments.items) else { return };
        if let Discussion::Delete(key) = &change
            && let Expected::Discussion { replies, .. } = &expected
            && !replies.is_empty()
        {
            let target = cx.weak_entity();
            let key = key.clone();
            dialog::confirm(
                cx,
                dialog::Confirm {
                    title: t("canvas.comments.delete").into(),
                    text: t("canvasComments.deleteThread").into(),
                    ok: t("canvas.comments.delete").into(),
                    danger: true,
                    on_ok: Rc::new(move |window, cx| {
                        let _ = target.update(cx, |this, cx| {
                            this.write_comment(Discussion::Delete(key.clone()), expected.clone(), window, cx);
                        });
                    }),
                },
            );
            return;
        }
        self.write_comment(change, expected, window, cx);
    }

    fn write_comment(&mut self, change: Discussion, expected: Expected, window: &Window, cx: &mut Context<Self>) {
        let Some(connection) = self.room.connection.clone() else { return };
        let state = &mut self.room.comments;
        if self.read_only || state.saving.is_some() {
            return;
        }
        let opened = state.thread.as_ref().map(|thread| thread.input.entity_id());
        if let Some(thread) = &mut state.thread {
            thread.close_on_save =
                matches!(&change, Discussion::Resolve(key, true) | Discussion::Delete(key) if thread.parent.as_ref() == Some(key));
        }
        state.sending = match &change {
            Discussion::Post(..) | Discussion::Reply(..) => opened,
            Discussion::Edit(..) => state.thread.as_ref().and_then(|thread| thread.editing.as_ref()).map(|edit| edit.input.entity_id()),
            _ => None,
        };
        let previous = state.sending.and_then(|id| state.unconfirmed.get(&id)).cloned();
        let continued = matches!(change, Discussion::Post(..) | Discussion::Reply(..))
            && state.sending.is_some_and(|id| state.begin_submission(id, &change, previous.as_ref().map(|receipt| &receipt.change), cx));
        state.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let result = shotpoet_core::spawn(submit(connection, change, expected, previous, continued)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.room.comments;
                state.saving = None;
                let sent = state.sending.take();
                if this.read_only {
                    return;
                }
                if let Ok(Ok(Outcome::Saved(receipt, expected))) = result {
                    receipt.apply(&expected, &mut state.items);
                    this.finish_comment(sent, &receipt.change, window, cx);
                } else {
                    if let Some(thread) = &mut state.thread {
                        thread.close_on_save = false;
                    }
                    this.cancel_close();
                    let message = match result {
                        Ok(Ok(Outcome::Changed)) => "canvasComments.changed",
                        Ok(Ok(Outcome::Unconfirmed(receipt, error))) => {
                            if let Some(id) = sent {
                                this.room.comments.unconfirmed.insert(id, receipt);
                            }
                            if let Some(error) = error {
                                this.check_room_access(&error, cx);
                            }
                            "canvasComments.unconfirmed"
                        }
                        Ok(Err(error)) => {
                            this.check_room_access(&error, cx);
                            "canvas.comments.failed"
                        }
                        _ => "canvas.comments.failed",
                    };
                    toast::error(cx, t(message));
                }
                this.resync_comments(cx);
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
