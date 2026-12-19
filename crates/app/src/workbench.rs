use std::{sync::Arc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use shotpoet_core::{
    agent::{Message, Project, Session},
    api::{Account, Client, Error},
};

/// 最近一页的消息数
const PAGE: u32 = 50;

/// 内容状态还会变化、需要按序号持续刷新的卡片种类
const LIVE_KINDS: [&str; 5] = ["todo", "plan", "question", "confirmation", "results"];

pub struct Workbench {
    client: Arc<Client>,
    account: Account,
    sign_out: Box<dyn Fn(&mut App)>,
    projects: Vec<Project>,
    project: Option<String>,
    sessions: Vec<Session>,
    session: Option<Session>,
    messages: Vec<Message>,
    composer: Entity<TextareaState>,
    scroll: ScrollHandle,
    /// 切换项目或对话时加一，丢弃之前发出的请求结果
    epoch: u64,
    follow: bool,
    error: Option<String>,
}

impl Workbench {
    pub fn new(client: Arc<Client>, account: Account, sign_out: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder("输入消息"));

        let mut this = Self {
            client,
            account,
            sign_out: Box::new(sign_out),
            projects: Vec::new(),
            project: None,
            sessions: Vec::new(),
            session: None,
            messages: Vec::new(),
            composer,
            scroll: ScrollHandle::new(),
            epoch: 0,
            follow: true,
            error: None,
        };

        this.load_projects(cx);
        this.poll(cx);

        this
    }

    fn fail(&mut self, error: &Error, cx: &mut Context<Self>) {
        self.error = Some(error.to_string());
        cx.notify();
    }

    fn load_projects(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.projects().await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(projects)) => {
                    this.projects = projects;
                    cx.notify();
                }
                Ok(Err(error)) => this.fail(&error, cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    fn create_project(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_project("").await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(project)) => {
                    let key = project.key.clone();
                    this.projects.insert(0, project);
                    this.select_project(&key, cx);
                }
                Ok(Err(error)) => this.fail(&error, cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    fn select_project(&mut self, key: &str, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.project = Some(key.to_owned());
        self.sessions.clear();
        self.session = None;
        self.messages.clear();
        cx.notify();

        let client = self.client.clone();
        let project = key.to_owned();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.sessions(&project).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(sessions)) => {
                        let first = sessions.first().map(|session| session.key.clone());
                        this.sessions = sessions;
                        match first {
                            Some(key) => this.select_session(&key, cx),
                            None => cx.notify(),
                        }
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn create_session(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_session(&project, "").await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(session)) => {
                        let key = session.key.clone();
                        this.sessions.insert(0, session);
                        this.select_session(&key, cx);
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn select_session(&mut self, key: &str, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.session = self.sessions.iter().find(|session| session.key == key).cloned();
        self.messages.clear();
        self.follow = true;
        cx.notify();

        self.fetch(epoch, 0, cx);
    }

    /// 读取消息并合并：`after` 为 0 时取最近一页，否则读取新消息与状态变化的卡片
    fn fetch(&mut self, epoch: u64, after: i64, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();
        let watched: Vec<i64> = self.messages.iter().filter(|message| LIVE_KINDS.contains(&message.kind.as_str())).map(|message| message.seq).collect();
        let limit = if after == 0 { PAGE } else { 0 };

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.messages(&session, after, limit, &watched).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(page)) => {
                        let changed = !page.messages.is_empty();
                        for message in page.messages {
                            match this.messages.iter_mut().find(|item| item.seq == message.seq) {
                                Some(item) => *item = message,
                                None => this.messages.push(message),
                            }
                        }
                        this.messages.sort_by_key(|message| message.seq);

                        if let Some(entry) = this.sessions.iter_mut().find(|item| item.key == page.session.key) {
                            *entry = page.session.clone();
                        }
                        this.session = Some(page.session);
                        this.error = None;

                        if changed && this.follow {
                            this.scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// 定时刷新当前对话：工作中每 1.5 秒一次，空闲时每 5 秒一次
    fn poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let busy = this.update(cx, |this, _| this.session.as_ref().is_some_and(Session::busy)).unwrap_or(false);
            cx.background_executor().timer(Duration::from_millis(if busy { 1500 } else { 5000 })).await;

            let alive = this.update(cx, |this, cx| {
                if this.session.is_some() {
                    let after = this.messages.last().map_or(0, |message| message.seq);
                    let epoch = this.epoch;
                    this.fetch(epoch, after, cx);
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let text = self.composer.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }

        self.composer.update(cx, |state, cx| state.set_value("", window, cx));
        self.follow = true;

        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.send_message(&session, &text).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(message)) => {
                        if !this.messages.iter().any(|item| item.seq == message.seq) {
                            this.messages.push(message);
                            this.messages.sort_by_key(|message| message.seq);
                        }
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();

        cx.spawn(async move |_, _| {
            let _ = shotpoet_core::spawn(async move { client.stop_session(&session).await }).await;
        })
        .detach();
    }
}

fn label(session: &Session) -> String {
    if session.title.is_empty() { "新对话".to_owned() } else { session.title.clone() }
}

/// 一条消息的界面
fn message_view(message: &Message) -> AnyElement {
    let user = message.role == "user";

    match message.kind.as_str() {
        "text" => {
            let body = TextView::markdown(("message", message.seq as usize), message.text().unwrap_or_default().to_owned());
            let row = div().h_flex().w_full().when(user, |row| row.justify_end());

            row.child(div().max_w(px(640.)).px_3().py_2().rounded(px(10.)).when(user, |bubble| bubble.bg(rgb(0xf1eee7))).child(body)).into_any_element()
        }
        "thought" => div().text_sm().opacity(0.55).child(message.text().unwrap_or_default().to_owned()).into_any_element(),
        "operation" | "event" => div().w_full().flex().justify_center().text_xs().opacity(0.6).child(message.text().unwrap_or_default().to_owned()).into_any_element(),
        "todo" => {
            let items = message.content.get("items").and_then(Value::as_array).cloned().unwrap_or_default();

            div()
                .v_flex()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .children(items.into_iter().map(|item| {
                    let mark = match item.get("status").and_then(Value::as_str) {
                        Some("completed") => "☑",
                        Some("in_progress") => "◐",
                        _ => "☐",
                    };

                    div().child(format!("{mark} {}", item.get("title").and_then(Value::as_str).unwrap_or_default()))
                }))
                .into_any_element()
        }
        "question" => {
            let questions = message.content.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();

            div()
                .v_flex()
                .gap_2()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .children(questions.into_iter().map(|question| {
                    let options: Vec<String> = question
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|options| options.iter().filter_map(|option| option.get("label").and_then(Value::as_str).map(str::to_owned)).collect())
                        .unwrap_or_default();

                    div()
                        .v_flex()
                        .gap_1()
                        .child(question.get("question").and_then(Value::as_str).unwrap_or_default().to_owned())
                        .child(div().text_sm().opacity(0.6).child(options.join(" / ")))
                }))
                .into_any_element()
        }
        "plan" => {
            let total = message.content.get("total").and_then(Value::as_i64).unwrap_or_default();
            let items = message.content.get("items").and_then(Value::as_array).map_or(0, Vec::len);
            let status = message.content.get("status").and_then(Value::as_str).unwrap_or_default();
            let note = message.content.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();

            div()
                .v_flex()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .child(div().child(format!("生成计划 · {items} 项 · {total} 积分 · {status}")))
                .child(div().text_sm().opacity(0.7).child(note))
                .into_any_element()
        }
        _ => {
            let note = message.content.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();

            div().v_flex().gap_1().p_3().rounded(px(10.)).border_1().child(div().child(message.kind.clone())).child(div().text_sm().opacity(0.7).child(note)).into_any_element()
        }
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.session.as_ref().is_some_and(Session::busy);

        let projects = self.projects.iter().map(|project| {
            let key = project.key.clone();
            let active = self.project.as_deref() == Some(project.key.as_str());

            div()
                .id(SharedString::from(format!("project-{}", project.key)))
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |item| item.bg(rgb(0xe8e4da)))
                .child(if project.name.is_empty() { "未命名项目".to_owned() } else { project.name.clone() })
                .on_click(cx.listener(move |this, _, _, cx| this.select_project(&key, cx)))
        });

        let sessions = self.sessions.iter().map(|session| {
            let key = session.key.clone();
            let active = self.session.as_ref().is_some_and(|current| current.key == session.key);

            div()
                .id(SharedString::from(format!("session-{}", session.key)))
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .text_sm()
                .when(active, |item| item.bg(rgb(0xe8e4da)))
                .child(label(session))
                .on_click(cx.listener(move |this, _, _, cx| this.select_session(&key, cx)))
        });

        let sidebar = div()
            .v_flex()
            .w(px(260.))
            .h_full()
            .flex_none()
            .p_3()
            .gap_2()
            .bg(rgb(0xfaf8f3))
            .child(div().h_flex().justify_between().items_center().child(div().text_lg().child("项目")).child(Button::new("new-project").label("新建").on_click(cx.listener(|this, _, _, cx| this.create_project(cx)))))
            .child(div().id("projects").v_flex().gap_1().flex_1().overflow_y_scroll().children(projects))
            .when(self.project.is_some(), |side| {
                side.child(div().h_flex().justify_between().items_center().child(div().child("对话")).child(Button::new("new-session").label("新建").on_click(cx.listener(|this, _, _, cx| this.create_session(cx)))))
                    .child(div().id("sessions").v_flex().gap_1().max_h(px(240.)).overflow_y_scroll().children(sessions))
            })
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(div().text_sm().child(if self.account.name.is_empty() { self.account.email.clone() } else { self.account.name.clone() }))
                    .child(div().text_xs().opacity(0.6).child(format!("积分 {}", self.account.credits)))
                    .child(Button::new("sign-out").label("退出登录").on_click(cx.listener(|this, _, _, cx| (this.sign_out)(cx)))),
            );

        let main = if self.session.is_some() {
            div()
                .v_flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .child(
                    div()
                        .id("messages")
                        .track_scroll(&self.scroll)
                        .v_flex()
                        .flex_1()
                        .gap_3()
                        .p_4()
                        .overflow_y_scroll()
                        .children(self.messages.iter().map(message_view)),
                )
                .when_some(self.error.clone(), |column, error| column.child(div().px_4().text_sm().text_color(rgb(0xb3261e)).child(error)))
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_3()
                        .child(Textarea::new(&self.composer).h(px(96.)))
                        .child(
                            div()
                                .h_flex()
                                .justify_end()
                                .gap_2()
                                .when(busy, |row| row.child(Button::new("stop").label("停止").on_click(cx.listener(|this, _, _, cx| this.stop(cx)))))
                                .child(Button::new("send").primary().label("发送").on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))),
                        ),
                )
        } else {
            div().flex_1().flex().items_center().justify_center().opacity(0.6).child(if self.project.is_some() { "新建或选择一个对话" } else { "选择或新建一个项目" })
        };

        div().h_flex().size_full().child(sidebar).child(main)
    }
}
