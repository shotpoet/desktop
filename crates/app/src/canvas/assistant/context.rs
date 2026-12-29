//! 发送和唤醒回合前核对本机修改、画布引用和对话状态

use super::super::{inspector::Launch, sync::editable};
use super::*;
use shotpoet_core::api::{Client, canvas::Content};

fn turn_boundary(message: &Message) -> bool {
    message.role == "user" || (message.role == "event" && message.text() == Some("The user stopped the agent"))
}

#[derive(Clone)]
pub(super) struct Turn {
    session: String,
    rewinds: i64,
    after: i64,
}

impl Turn {
    pub(super) fn capture(chat: &Assistant) -> Option<Self> {
        let session = chat.session()?;
        // 发送回执可能先于轮询到达，停止时按界面上已显示的消息核对回合
        let after = chat.messages.last()?.seq;
        Some(Self { session: session.key.clone(), rewinds: session.rewinds, after })
    }

    fn matches(&self, session: &Session, messages: &[Message]) -> bool {
        session.key == self.session
            && session.rewinds == self.rewinds
            && session.busy()
            && !messages.iter().rev().take_while(|m| m.seq > self.after).any(turn_boundary)
    }

    pub(super) fn current(&self, chat: &Assistant) -> bool {
        chat.session().is_some_and(|s| self.matches(s, &chat.messages))
    }

    pub(super) async fn verify(&self, client: &Client) -> Result<bool, Error> {
        let page = client.messages(&self.session, self.after, 0, &[]).await?;
        Ok(self.matches(&page.session, &page.messages))
    }
}

#[derive(Clone, Default)]
pub(super) struct References {
    inputs: Option<Launch>,
    names: BTreeMap<String, String>,
}

fn name(node: &Value) -> &str {
    node["name"].as_str().unwrap_or_default()
}

impl References {
    pub(super) fn capture(canvas: &Canvas, input: &MessageInput) -> Self {
        let ids = input.mentions.iter().filter_map(|m| m.node.as_deref());
        if ids.clone().next().is_none() {
            return Self::default();
        }
        let inputs = Launch::capture(canvas, ids);
        let names = canvas.nodes.iter().filter(|n| inputs.includes(key(n))).map(|n| (key(n).to_owned(), name(n).to_owned())).collect();
        Self { inputs: Some(inputs), names }
    }

    fn matches(&self, canvas: &Canvas) -> bool {
        self.inputs.as_ref().is_none_or(|review| review.matches(&canvas.nodes))
            && self.names.iter().all(|(id, old)| canvas.node(id).is_some_and(|n| name(n) == old))
    }
}

pub(super) struct Check {
    board: String,
    slug: String,
    client: String,
    team: Option<String>,
    session: String,
    rewinds: i64,
    after: i64,
    cards: BTreeMap<i64, Value>,
    settles_questions: bool,
    references: References,
    queue_epoch: Option<u64>,
    strict: bool,
}

pub(super) struct Checked {
    content: Content,
    total: usize,
    removed: Vec<String>,
    same_board: bool,
    same_session: bool,
}

impl Check {
    pub(super) fn prepare(canvas: &Canvas, action: &ChatAction, cx: &App) -> Option<Self> {
        let chat = &canvas.assistant;
        let references = match action {
            ChatAction::Send(_, _, Some(id)) => chat.composer.queue.iter().find(|q| q.id == *id)?.references.clone(),
            ChatAction::Send(input, _, _) => References::capture(canvas, input),
            ChatAction::Continue | ChatAction::Answer(..) | ChatAction::Decline(..) => References::default(),
            _ => return None,
        };
        let cards = chat
            .messages
            .iter()
            .filter(|m| pending(m))
            .filter(|m| match action {
                ChatAction::Answer(id, ..) | ChatAction::Decline(id, ..) => m.content["key"] == *id,
                ChatAction::Send(..) | ChatAction::Continue => m.kind == "question",
                _ => false,
            })
            .map(|m| (m.seq, m.content.clone()))
            .collect();
        let queued = matches!(action, ChatAction::Send(_, _, Some(_)));
        Some(Self {
            board: canvas.board.clone(),
            slug: canvas.slug.clone(),
            client: canvas.client_key.clone(),
            team: canvas.store.read(cx).account.workspace.as_ref().map(|t| t.key.clone()),
            session: chat.current.clone(),
            rewinds: chat.session().map_or(0, |s| s.rewinds),
            after: chat.after,
            cards,
            settles_questions: matches!(action, ChatAction::Send(..) | ChatAction::Continue),
            references,
            queue_epoch: queued.then_some(chat.queue_epoch),
            strict: matches!(action, ChatAction::Continue) || (queued && !chat.busy()),
        })
    }

    fn changed(&self) -> &'static str {
        if self.queue_epoch.is_some() { "canvasAgent.composer.queueChanged" } else { "canvasAgent.composer.changed" }
    }

    pub(super) fn issue(&self, canvas: &Canvas, action: &ChatAction, cx: &App) -> Option<&'static str> {
        let chat = &canvas.assistant;
        if !canvas.agent_enabled(cx)
            || self.board != canvas.board
            || self.team.as_deref() != canvas.store.read(cx).account.workspace.as_ref().map(|t| t.key.as_str())
            || self.session != chat.current
            || self.queue_epoch.is_some_and(|epoch| epoch != chat.queue_epoch || !canvas.queue_visible(cx))
            || (!self.session.is_empty() && chat.session().is_none())
            || (matches!(action, ChatAction::Answer(..) | ChatAction::Decline(..)) && self.cards.is_empty())
        {
            return Some("canvasAgent.activity.changed");
        }
        if chat.activity.limited() {
            return Some("errors.http.tooManyRequests");
        }
        if let ChatAction::Send(input, ..) = action {
            if let Some(error) = canvas.mention_issue(&input.mentions, cx) {
                return Some(error);
            }
            if input.mentions.iter().filter_map(|m| m.node.as_deref()).any(|id| canvas.node(id).is_none()) {
                return Some("canvas.chat.nodesGone");
            }
        }
        if let Some(issue) = canvas.unsaved_agent_input(self.references.inputs.as_ref()) {
            return Some(issue);
        }
        (!self.references.matches(canvas)).then(|| self.changed())
    }

    async fn current_session(&self, client: &Client) -> Result<bool, Error> {
        if self.session.is_empty() {
            return Ok(true);
        }
        let watched = self.cards.keys().copied().collect::<Vec<_>>();
        let limit = if self.after == 0 { MESSAGE_PAGE } else { 0 };
        let page = client.messages(&self.session, self.after, limit, &watched).await?;
        Ok(self.session == page.session.key
            && self.rewinds == page.session.rewinds
            && !(self.strict && page.session.busy())
            && !page.messages.iter().any(|m| {
                (m.seq > self.after && (self.strict || turn_boundary(m)))
                    // 发送文字时站点会跳过所有未作答的问题
                    || (self.settles_questions && m.kind == "question" && pending(m) && !self.cards.contains_key(&m.seq))
            })
            && self.cards.iter().all(|(seq, content)| page.messages.iter().any(|m| m.seq == *seq && m.content == *content)))
    }

    pub(super) async fn read(&self, client: &Client, since: i64) -> Result<Checked, Error> {
        let board = async {
            if since > 0 {
                let delta = client.canvas_delta(&self.client, &self.board, since).await?;
                let valid = delta.content.at >= since;
                Ok((delta.content, delta.total, delta.removed, valid))
            } else {
                let snapshot = client.canvas_snapshot(&self.client, &self.slug, self.team.as_deref()).await?;
                let total = snapshot.content.nodes.len();
                Ok((snapshot.content, total, Vec::new(), key(&snapshot.board) == self.board))
            }
        };
        let ((content, total, removed, same_board), same_session) = tokio::try_join!(board, self.current_session(client))?;
        Ok(Checked { content, total, removed, same_board, same_session })
    }

    pub(super) fn accept(&self, canvas: &mut Canvas, checked: &Checked, cx: &mut Context<Canvas>) -> Option<&'static str> {
        let client = canvas.client(cx);
        if checked.same_board && !editable(&client, &checked.content) {
            canvas.downgrade(cx);
            return Some("errors.http.forbidden");
        }
        if !checked.same_session {
            return Some("canvasAgent.activity.changed");
        }
        let relevant = |id: &str| self.references.inputs.as_ref().is_none_or(|r| r.includes(id));
        if client.is_canvas_guest()
            || !checked.same_board
            || checked.content.at < canvas.at
            || canvas.busy
            || !canvas.writes.is_empty()
            || (self.references.inputs.is_none() && checked.total != canvas.nodes.len())
            || checked.removed.iter().any(|id| relevant(id) && canvas.node(id).is_some())
            || (checked.content.at == 0 && self.references.inputs.as_ref().is_some_and(|r| !r.matches(&checked.content.nodes)))
            || checked
                .content
                .nodes
                .iter()
                .filter(|node| relevant(key(node)))
                .any(|node| canvas.node(key(node)).is_none_or(|old| !Launch::same_content(old, node)))
        {
            return Some(self.changed());
        }
        None
    }
}

impl Canvas {
    pub(super) fn cancel_prompt(&mut self, issue: &str, cx: &mut Context<Self>) {
        self.assistant.saving = false;
        self.assistant.composer.pause_queue();
        self.cancel_close();
        toast::error(cx, t(issue));
        cx.notify();
    }
}
