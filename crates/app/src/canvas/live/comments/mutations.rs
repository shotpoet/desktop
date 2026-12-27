//! 评论写入。核对编辑时的内容，写入结束后只处理发起请求的输入框

use super::*;
use crate::ui::dialog;

#[derive(Clone, PartialEq)]
enum Expected {
    New,
    Body(String),
    Position(Spot),
    Discussion { text: String, replies: Vec<(String, String)>, resolved: bool },
}

fn entry<'a>(items: &'a [Comment], key: &str) -> Option<&'a Comment> {
    items.iter().flat_map(|item| std::iter::once(item).chain(&item.replies)).find(|item| item.key == key)
}

impl Expected {
    fn from_items(change: &Discussion, items: &[Comment]) -> Option<Self> {
        match change {
            Discussion::Post(..) | Discussion::Reply(..) => Some(Self::New),
            Discussion::Edit(key, _) => {
                let item = entry(items, key)?;
                (item.mine && item.deletable).then(|| Self::Body(item.text.clone()))
            }
            Discussion::Move(key, _) => Some(Self::Position(entry(items, key)?.spot.clone())),
            Discussion::Delete(key) | Discussion::Resolve(key, _) => {
                let item = entry(items, key)?;
                if matches!(change, Discussion::Delete(_)) && !item.deletable {
                    return None;
                }
                Some(Self::Discussion {
                    text: item.text.clone(),
                    replies: item.replies.iter().map(|reply| (reply.key.clone(), reply.text.clone())).collect(),
                    resolved: item.resolved,
                })
            }
        }
    }
}

impl Canvas {
    pub(super) fn submit_comment(&mut self, input: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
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
            Discussion::Reply(key.clone(), text)
        } else {
            Discussion::Post(thread.spot.clone(), text)
        };
        state.remember(input, cx);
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
        state.remember(&input, cx);
        self.submit_comment(&input, window, cx);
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
        let close = match &change {
            Discussion::Post(_, _) | Discussion::Resolve(_, true) => true,
            Discussion::Delete(key) => state.thread.as_ref().and_then(|it| it.parent.as_ref()) == Some(key),
            _ => false,
        };
        let posted = matches!(change, Discussion::Post(..));
        let editing = matches!(change, Discussion::Edit(..));
        state.sending = match &change {
            Discussion::Post(..) | Discussion::Reply(..) => opened,
            Discussion::Edit(..) => state.thread.as_ref().and_then(|thread| thread.editing.as_ref()).map(|edit| edit.input.entity_id()),
            _ => None,
        };
        state.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                // 确认框打开期间或实时连接断开时，其他成员仍可能修改同一条讨论
                if expected != Expected::New {
                    let latest = connection.comments().await?;
                    if Expected::from_items(&change, &latest).as_ref() != Some(&expected) {
                        return Ok::<_, Error>(false);
                    }
                }
                connection.discuss(change).await?;
                Ok(true)
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.room.comments;
                state.saving = None;
                let sent = state.sending.take();
                if this.read_only {
                    return;
                }
                if let Ok(Ok(true)) = result {
                    if let Some(id) = sent {
                        state.forget(id);
                    }
                    if let Some(thread) = &mut state.thread {
                        if close && Some(thread.input.entity_id()) == opened {
                            if posted {
                                state.active = false;
                            }
                            if thread.focused(window, cx) {
                                this.focus.focus(window, cx);
                            }
                            state.thread = None;
                        } else if editing && thread.editing.as_ref().is_some_and(|edit| Some(edit.input.entity_id()) == sent) {
                            state.finish_edit(window, cx);
                        } else if Some(thread.input.entity_id()) == sent {
                            thread.input.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                            thread.sent_reply = true;
                        }
                    }
                } else {
                    this.closing = false;
                    if let Ok(Err(ref error)) = result {
                        this.check_room_access(error, cx);
                    }
                    toast::error(cx, t(if matches!(result, Ok(Ok(false))) { "canvasComments.changed" } else { "canvas.comments.failed" }));
                }
                // 忽略写入前发出的读取，新的完整快照包含保存期间收到的增量
                this.room.comments.reading = None;
                this.room.comments.pending = false;
                this.reload_comments(cx);
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
