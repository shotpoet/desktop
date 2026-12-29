//! 团队设置中的表单与成员操作

use super::*;
use crate::account::{SwitchAccount, confirm_agent_exit};

#[derive(Clone)]
pub(super) enum Form {
    Create,
    Rename,
    Invite,
    Join,
    DefaultCap,
    Member(String),
}

pub(super) struct Editor {
    pub(super) form: Form,
    input: Entity<InputState>,
    key: Entity<InputState>,
    option: String,
    pub(super) invitation: Option<(String, Invitation)>,
    switch_error: Option<String>,
    focus_pending: bool,
}

impl SwitchAccount {
    pub(crate) fn respond(&self, error: Option<String>, cx: &mut App) {
        let _ = self.panel.update(cx, |panel, cx| {
            if let Some(editor) = panel.editor.as_mut() {
                editor.switch_error = error;
                cx.notify();
                if editor.switch_error.is_none() {
                    panel.confirm_switch(cx);
                }
            }
        });
    }
}

impl Editor {
    pub(super) fn focus_input(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_pending) {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
    }
}

fn hint(value: String, p: Palette) -> Div {
    div().mt(px(10.)).t_caption().text_color(p.tertiary).child(value)
}

fn cap_value(input: &str) -> Result<i64, String> {
    let cap = input.parse::<i64>().ok().filter(|_| input.bytes().all(|c| c.is_ascii_digit())).ok_or_else(|| t("errors.team.capFormat"))?;
    if cap > 100_000_000 {
        return Err(t_with("errors.team.capRange", &[("count", group(100_000_000))]));
    }
    Ok(cap)
}

fn name_value(input: &str) -> Result<String, String> {
    if input.chars().count() > 40 {
        Err(t_with("errors.team.nameLength", &[("count", "40".into())]))
    } else if input.is_empty() {
        Err(text("name"))
    } else {
        Ok(input.to_owned())
    }
}

fn manages_cap(detail: &Detail, member: &Member) -> bool {
    detail.team.role == "owner" || (detail.team.role == "admin" && member.role != "owner")
}

fn member<'a>(detail: &'a Detail, key: &str) -> Option<&'a Member> {
    detail.members.iter().find(|m| m.key == key)
}

impl TeamPanel {
    pub(super) fn open(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let data = self.detail.as_ref();
        let mut initial = String::new();
        let mut option = String::new();
        let placeholder = match &form {
            Form::Member(key) => {
                let Some(m) = data.and_then(|d| member(d, key)) else { return };
                option = m.cap_mode.clone().unwrap_or_else(|| "default".into());
                if option == "custom" {
                    initial = m.cap.map(|n| n.to_string()).unwrap_or_default();
                }
                text("capPlaceholder")
            }
            Form::DefaultCap => {
                initial = data.and_then(|d| d.member_cap).map(|cap| cap.to_string()).unwrap_or_default();
                text("noLimit")
            }
            Form::Rename => {
                initial = data.map(|d| d.team.name.clone()).unwrap_or_default();
                text("name")
            }
            Form::Create => text("name"),
            Form::Invite => {
                option = "member".into();
                text("columns.email")
            }
            Form::Join => text("link"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let key = cx.new(|cx| InputState::new(window, cx).placeholder(text("keyPlaceholder")));
        input.update(cx, |s, cx| s.set_value(initial, window, cx));
        for entry in [&input, &key] {
            cx.subscribe(entry, |this, source, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(editor) = this.editor.as_mut()
                    && (editor.input == source || editor.key == source)
                {
                    editor.invitation = None;
                    editor.switch_error = None;
                    cx.notify();
                }
            })
            .detach();
        }
        let focus_pending = !matches!(form, Form::Member(_));
        self.editor = Some(Editor { form, input, key, option, invitation: None, switch_error: None, focus_pending });
        cx.notify();
    }

    fn preview(&mut self, key: String, cx: &mut Context<Self>) {
        let client = self.store.read(cx).client.clone();
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let token = key.clone();
            let result = shotpoet_core::spawn(async move { client.team_invitation(&token).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                cx.notify();
                let Some(editor) = &mut this.editor else { return };
                if !matches!(editor.form, Form::Join)
                    || this.store.read(cx).client.team_invitation_key(&editor.input.read(cx).value()).as_ref() != Some(&key)
                {
                    return;
                }
                match result {
                    Ok(Ok(info)) => editor.invitation = Some((key, info)),
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    Ok(Err(Error::Status { status: 404, .. })) => toast::error(cx, text("join.invalid")),
                    _ => toast::error(cx, text("join.failed")),
                }
            });
        })
        .detach();
    }

    fn wrong_account(&self, cx: &App) -> Option<(&Editor, &Invitation)> {
        let editor = self.editor.as_ref().filter(|e| matches!(e.form, Form::Join))?;
        let (key, info) = editor.invitation.as_ref()?;
        let client = &self.store.read(cx).client;
        (!self.canvas
            && !self.busy(cx)
            && info.state == "pending"
            && !info.matches
            && client.has_session()
            && !client.workspace_gone()
            && client.team_invitation_key(&editor.input.read(cx).value()).as_ref() == Some(key))
        .then_some((editor, info))
    }

    fn switch_account(&self, confirmed: bool, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        self.store.update(cx, |store, cx| cx.emit(SwitchAccount { panel, confirmed, _hold: store.agent_exit.clone() }));
    }

    fn confirm_switch(&self, cx: &mut Context<Self>) {
        let Some((editor, info)) = self.wrong_account(cx) else { return };
        let input = editor.input.entity_id();
        let store = self.store.read(cx);
        let navigation = store.start.navigation;
        let discard = store.unsent_agent(cx);
        let panel = cx.weak_entity();
        let request = dialog::Confirm {
            title: text("join.switchAccount").into(),
            text: with("join.wrongAccount", &[("email", info.email.clone())]).into(),
            ok: t(if discard { "agentExit.logOut" } else { "nav.logOut" }).into(),
            danger: true,
            on_ok: Rc::new(move |_, cx| {
                let _ = panel.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    if store.start.navigation != navigation || this.wrong_account(cx).is_none_or(|(e, _)| e.input.entity_id() != input) {
                        return;
                    }
                    if !discard && store.unsent_agent(cx) {
                        return this.confirm_switch(cx);
                    }
                    this.switch_account(true, cx);
                });
            }),
        };
        if discard {
            confirm_agent_exit(&self.store, request, cx);
        } else {
            dialog::confirm(cx, request);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let Some(e) = &self.editor else { return };
        let input = e.input.read(cx).value();
        let value = input.trim();
        let data = self.detail.as_ref();
        if matches!(e.form, Form::Join) && e.invitation.is_none() {
            let Some(key) = self.store.read(cx).client.team_invitation_key(value) else {
                toast::error(cx, text("linkHint"));
                return;
            };
            self.preview(key, cx);
            return;
        }
        let change = (|| -> Result<Change, String> {
            Ok(match &e.form {
                Form::Create if self.creatable(cx) => {
                    let key = e.key.read(cx).value().trim().to_ascii_lowercase();
                    if !key.is_empty()
                        && (!(3..=32).contains(&key.len())
                            || !key.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))
                    {
                        return Err(with("keyHint", &[("min", "3".into()), ("max", "32".into())]));
                    }
                    Change::Create { name: name_value(value)?, key }
                }
                Form::Rename if data.is_some_and(|d| d.team.role == "owner") => Change::Rename(name_value(value)?),
                Form::Invite if data.is_some_and(|d| manager(&d.team.role)) => {
                    if !value.split_once('@').is_some_and(|(name, domain)| {
                        !name.is_empty()
                            && !domain.contains('@')
                            && domain.split_once('.').is_some_and(|(part, ext)| !part.is_empty() && !ext.is_empty())
                    }) || value.contains(char::is_whitespace)
                    {
                        return Err(t("errors.auth.emailInvalid"));
                    }
                    let role = if e.option == "admin" && data.is_some_and(|d| d.team.role == "owner") { "admin" } else { "member" };
                    Change::Invite { email: value.to_owned(), role }
                }
                Form::Join => {
                    let (key, info) = e.invitation.as_ref().ok_or_else(|| text("join.invalidTitle"))?;
                    if info.state != "pending"
                        || !info.matches
                        || self.store.read(cx).client.team_invitation_key(value).as_ref() != Some(key)
                    {
                        return Err(text("join.invalidTitle"));
                    }
                    Change::Accept(key.clone())
                }
                Form::DefaultCap if data.is_some_and(|d| manager(&d.team.role)) => {
                    Change::DefaultCap(if value.is_empty() { None } else { Some(cap_value(value)?) })
                }
                Form::Member(key) if data.is_some_and(|d| member(d, key).is_some_and(|m| manages_cap(d, m))) => {
                    let (mode, cap) = match e.option.as_str() {
                        "custom" => ("custom", Some(cap_value(value)?)),
                        "unlimited" => ("unlimited", None),
                        _ => ("default", None),
                    };
                    Change::SetCap { member: key.clone(), mode, cap }
                }
                _ => return Err(t("errors.team.forbidden")),
            })
        })();
        match change {
            Ok(action) => self.change(action, cx),
            Err(error) => toast::error(cx, error),
        }
    }
}
impl TeamPanel {
    fn options(&self, e: &Editor, group: &str, choices: &[&str], cx: &Context<Self>) -> Div {
        let options = choices.iter().map(|&s| (s.to_owned(), text(&format!("{group}.{s}")), e.option == s)).collect();
        chips(
            "team-option",
            options,
            callback(cx, |this, choice, _, cx| {
                if this.busy(cx) {
                    return;
                }
                if let Some(editor) = &mut this.editor {
                    editor.option = choice;
                    editor.focus_pending = editor.option == "custom";
                    cx.notify();
                }
            }),
            cx.theme(),
        )
    }

    pub(super) fn form_view(&self, e: &Editor, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = cx.theme();
        let busy = self.busy(cx);
        let mut form = div().mt(px(18.));
        let mut save = Some(text("save"));
        let mut disabled = false;
        let mut footer = None;
        let mut switch_account = false;
        let title = match &e.form {
            Form::Create | Form::Rename => {
                form = form.child(labeled(text("name"), field::input(&e.input, window, cx), p));
                disabled = e.input.read(cx).value().trim().is_empty();
                if matches!(e.form, Form::Create) {
                    form = form
                        .child(labeled(text("key"), field::input(&e.key, window, cx), p))
                        .child(hint(with("keyHint", &[("min", "3".into()), ("max", "32".into())]), p))
                        .child(hint(text("createHint"), p));
                    save = Some(text("createButton"));
                    text("createTitle")
                } else {
                    text("rename")
                }
            }
            Form::Invite => {
                form = form.child(labeled(text("columns.email"), field::input(&e.input, window, cx), p));
                if self.detail.as_ref().is_some_and(|d| d.team.role == "owner") {
                    form = form.child(labeled(text("columns.role"), self.options(e, "roles", &["member", "admin"], cx), p));
                }
                form = form.child(hint(text("inviteHint"), p));
                disabled = e.input.read(cx).value().trim().is_empty();
                save = Some(text("inviteButton"));
                text("invite")
            }
            Form::Join => {
                form = form.child(labeled(text("link"), field::input(&e.input, window, cx), p));
                disabled = e.input.read(cx).value().trim().is_empty();
                if let Some((_, info)) = &e.invitation {
                    let (name, message) = if info.state == "accepted" && info.matches {
                        save = None;
                        (info.team.clone(), text("join.accepted"))
                    } else if info.state != "pending" {
                        save = None;
                        (text("join.invalidTitle"), text("join.invalid"))
                    } else {
                        let name = with("join.title", &[("team", info.team.clone())]);
                        if info.matches {
                            save = Some(text("join.accept"));
                            (name, with("join.text", &[("inviter", info.inviter.clone())]))
                        } else {
                            save = None;
                            let mut message = with("join.wrongAccount", &[("email", info.email.clone())]);
                            if self.canvas {
                                let account = &self.store.read(cx).account;
                                let name = crate::ui::account_name(&account.name, &account.email);
                                message = format!("{message}\n{} → {name} → {}", t("common.back"), t("nav.logOut"));
                            } else {
                                switch_account = true;
                            }
                            (name, message)
                        }
                    };
                    form = form.child(div().mt(px(18.)).t_body_strong().child(name)).child(hint(message, p));
                    if let Some(error) = &e.switch_error {
                        form = form.child(hint(error.clone(), p).text_color(p.warning));
                    }
                } else {
                    save = Some(text("preview"));
                    form = form.child(hint(text("linkHint"), p));
                }
                text("join.accept")
            }
            Form::DefaultCap => {
                form = form
                    .child(labeled(text("limit"), field::input(&e.input, window, cx), p))
                    .child(hint(text("defaultCapHint"), p))
                    .child(hint(text("capHint"), p));
                text("defaultCap")
            }
            Form::Member(key) => {
                save = None;
                if let Some(d) = &self.detail
                    && let Some(m) = member(d, key)
                {
                    form = form
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap(px(8.))
                                .child(status_pill(role(&m.role), p))
                                .child(div().min_w_0().truncate().t_body().child(m.email.clone())),
                        )
                        .child(hint(format!("{} · {}", text("joinedAt"), format_datetime(&m.joined_at)), p));
                    if let Some(used) = m.used.filter(|_| m.me || manager(&d.team.role)) {
                        form = form.child(hint(format!("{} · {} / {}", text("columns.usage"), group(used), limit(m.cap)), p));
                    }
                    if manages_cap(d, m) {
                        save = Some(text("save"));
                        form = form
                            .child(labeled(text("limit"), self.options(e, "capModes", &["default", "unlimited", "custom"], cx), p))
                            .when(e.option == "custom", |el| el.child(div().mt(px(12.)).child(field::input(&e.input, window, cx))))
                            .child(hint(with("capDefault", &[("limit", limit(d.member_cap))]), p))
                            .child(hint(text("capHint"), p));
                    }
                    if m.role != "owner" {
                        footer = self.member_actions(d, m, cx);
                    }
                    m.name.clone()
                } else {
                    text("members")
                }
            }
        };
        let cancel = if save.is_some() { "common.cancel" } else { "common.back" };
        panel("team-form")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if !this.busy(cx) {
                        this.editor = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }))
            .child(section_title(title, true, p).truncate())
            .child(form)
            .child(
                div()
                    .mt(px(24.))
                    .h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(button::outline("team-cancel", t(cancel)).disabled(busy).on_click(cx.listener(|this, _, _, cx| {
                        this.editor = None;
                        cx.notify();
                    })))
                    .when(switch_account, |el| {
                        el.child(
                            button::dark("team-switch-account", text("join.switchAccount"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.switch_account(false, cx))),
                        )
                    })
                    .when_some(save, |el, title| {
                        el.child(
                            button::dark("team-submit", title)
                                .busy(busy || disabled)
                                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                        )
                    }),
            )
            .children(footer)
    }

    fn member_actions(&self, data: &Detail, m: &Member, cx: &Context<Self>) -> Option<Div> {
        let p = cx.theme();
        let mut actions = div().mt(px(28.)).pt(px(20.)).border_t_1().border_color(p.border).h_flex().flex_wrap().gap(px(8.));
        let busy = self.busy(cx);
        if m.me {
            if self.inside(&data.team.key, cx) && self.canvas {
                return None;
            }
            let team = data.team.name.clone();
            actions = actions.child(
                button::danger("team-leave", text("leave"))
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm(Change::Leave, "leave", &[("team", team.clone())], cx))),
            );
        } else if manager(&data.team.role) {
            if data.team.role == "owner" {
                let (label, role) = if m.role == "admin" { ("makeMember", "member") } else { ("makeAdmin", "admin") };
                let role = Change::Role { member: m.key.clone(), role };
                let transfer = Change::Transfer(m.key.clone());
                let name = m.name.clone();
                actions = actions
                    .child(
                        button::outline("team-role", text(label))
                            .small()
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.change(role.clone(), cx))),
                    )
                    .child(button::outline("team-transfer", text("transfer")).small().disabled(busy).on_click(
                        cx.listener(move |this, _, _, cx| this.confirm(transfer.clone(), "transfer", &[("name", name.clone())], cx)),
                    ));
            }
            let remove = Change::Remove(m.key.clone());
            let name = m.name.clone();
            actions = actions.child(
                button::danger("team-remove", text("remove"))
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm(remove.clone(), "remove", &[("name", name.clone())], cx))),
            );
        } else {
            return None;
        }
        Some(actions)
    }
}
