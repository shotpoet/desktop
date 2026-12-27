//! 团队设置页

use super::*;

impl TeamPanel {
    fn form_button(&self, id: impl Into<ElementId>, label: &str, form: Form, cx: &Context<Self>) -> button::Btn {
        button::outline(id, text(label))
            .small()
            .disabled(self.busy(cx))
            .on_click(cx.listener(move |this, _, window, cx| this.open(form.clone(), window, cx)))
    }

    fn overview(&self, data: &Detail, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let team = &data.team;
        let inside = self.inside(&team.key, cx);
        let manage = manager(&team.role);
        let workspace = text(if inside { "workspaceInside" } else { "workspaceHint" });
        let switch = (!self.canvas).then(|| {
            let key = if inside { String::new() } else { team.key.clone() };
            button::outline("team-switch", text(if inside { "switchPersonal" } else { "switchTo" }))
                .small()
                .disabled(self.busy(cx))
                .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(SwitchWorkspace(key.clone())))))
                .into_any_element()
        });
        let heading = div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .child(div().min_w_0().truncate().t_heading().child(team.name.clone()))
            .child(status_pill(role(&team.role), p).flex_none())
            .child(div().flex_1())
            .when(team.role == "owner", |d| d.child(self.form_button("rename-team", "rename", Form::Rename, cx)));
        let default_cap = if manage {
            button::outline("cap-default", limit(data.member_cap))
                .small()
                .disabled(self.busy(cx))
                .on_click(cx.listener(|this, _, window, cx| this.open(Form::DefaultCap, window, cx)))
                .into_any_element()
        } else {
            div().t_body_strong().child(limit(data.member_cap)).into_any_element()
        };
        let seats = with(
            if data.seat_limit.is_some() { "seats" } else { "seatsUnlimited" },
            &[("used", group(data.seats)), ("limit", data.seat_limit.map(group).unwrap_or_default())],
        );
        let full = data.seat_limit.is_some_and(|n| n <= data.seats);
        let mut root = div()
            .mt(px(24.))
            .child(heading)
            .child(div().mt(px(4.)).t_caption().text_color(p.tertiary).child(with("keyValue", &[("key", team.key.clone())])))
            .child(setting(text("workspace"), workspace, false, switch, p))
            .child(setting(
                text("balance"),
                with("credits", &[("count", data.credits.to_string()), ("amount", group(data.credits))]),
                false,
                None,
                p,
            ))
            .child(setting(text("defaultCap"), text("defaultCapHint"), false, Some(default_cap), p))
            .child(
                div()
                    .mt(px(28.))
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().t_heading().child(text("members")))
                    .child(div().flex_1().t_caption().tabular().text_color(p.tertiary).child(seats))
                    .when(manage, |d| {
                        d.child(self.form_button("team-invite", "invite", Form::Invite, cx).icon("plus").busy(full || self.busy(cx)))
                    }),
            )
            .when(manage && full, |d| d.child(div().mt(px(6.)).t_caption().text_color(p.warning).child(text("seatsFull"))));
        let cols = [Col::Fr(1.5), Col::Fr(0.87), Col::Fr(1.3), Col::Px(92.)];
        let headers = header_labels(&["account.team.columns.member", "account.team.columns.role", "account.team.columns.usage", ""]);
        root = root.child(div().mt(px(14.)).child(table_header(&cols, headers, false, p)));
        for (i, member) in data.members.iter().enumerate() {
            let name = if member.me { format!("{} {}", member.name, text("you")) } else { member.name.clone() };
            let usage = member
                .used
                .filter(|_| manage || member.me)
                .map(|used| format!("{} / {}", group(used), limit(member.cap)))
                .unwrap_or_else(|| "—".into());
            let can_edit = manage && (team.role == "owner" || member.role != "owner");
            root = root.child(table_row(
                &cols,
                vec![
                    div()
                        .w_full()
                        .pr(px(8.))
                        .child(div().truncate().child(name))
                        .child(div().truncate().text_color(p.tertiary).child(member.email.clone()))
                        .into_any_element(),
                    div().truncate().child(role(&member.role)).into_any_element(),
                    div().truncate().tabular().child(usage).into_any_element(),
                    div()
                        .w_full()
                        .h_flex()
                        .justify_end()
                        .child(self.form_button(
                            ("team-member", i),
                            if can_edit { "manage" } else { "view" },
                            Form::Member(member.key.clone()),
                            cx,
                        ))
                        .into_any_element(),
                ],
                p,
            ));
        }
        if manage && !data.invites.is_empty() {
            let cols = [Col::Fr(1.6), Col::Fr(1.), Col::Fr(1.), Col::Px(180.)];
            root =
                root.child(div().mt(px(26.)).child(section_title(text("invites"), false, p))).child(div().mt(px(12.)).child(table_header(
                    &cols,
                    header_labels(&["account.team.columns.email", "account.team.columns.role", "account.team.columns.expires", ""]),
                    false,
                    p,
                )));
            for (i, invite) in data.invites.iter().enumerate() {
                let resend = Change::Resend(invite.key.clone());
                let revoke = Change::Revoke(invite.key.clone());
                let row = div()
                    .w_full()
                    .h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        button::outline(("resend", i), text("resend"))
                            .small()
                            .disabled(self.busy(cx))
                            .on_click(cx.listener(move |this, _, _, cx| this.change(resend.clone(), cx))),
                    )
                    .child(
                        button::outline(("revoke", i), text("revoke"))
                            .small()
                            .disabled(self.busy(cx))
                            .on_click(cx.listener(move |this, _, _, cx| this.change(revoke.clone(), cx))),
                    );
                root = root.child(table_row(
                    &cols,
                    vec![
                        div()
                            .w_full()
                            .pr(px(8.))
                            .child(div().truncate().child(invite.email.clone()))
                            .child(div().truncate().text_color(p.tertiary).child(with("invitedBy", &[("name", invite.inviter.clone())])))
                            .into_any_element(),
                        div().truncate().child(role(&invite.role)).into_any_element(),
                        div().tabular().child(format_date(&invite.expires_at)).into_any_element(),
                        row.into_any_element(),
                    ],
                    p,
                ));
            }
        }
        root
    }
}

impl Render for TeamPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = &mut self.editor {
            editor.focus_input(window, cx);
        }
        if let Some(editor) = &self.editor {
            return self.form_view(editor, window, cx).into_any_element();
        }
        let p = cx.theme();
        let mut body = panel("team-settings").child(
            div()
                .h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().t_heading().child(text("title")))
                .child(
                    button::outline("team-reload", text("refresh"))
                        .small()
                        .disabled(self.busy(cx))
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .child(self.form_button("join-team", "join.accept", Form::Join, cx))
                .when(self.creatable(cx), |d| d.child(self.form_button("create-team", "create", Form::Create, cx).icon("plus"))),
        );
        if self.teams.len() > 1 {
            let choices =
                self.teams.iter().map(|team| (team.key.clone(), team.name.clone(), Some(&team.key) == self.selected.as_ref())).collect();
            let select = callback(cx, |this, key, _, cx| {
                if !this.busy(cx) && this.selected.as_ref() != Some(&key) {
                    this.selected = Some(key);
                    this.detail = None;
                    this.reload(cx);
                }
            });
            body = body.child(div().mt(px(14.)).child(chips("team-choice", choices, select, p)));
        }
        if let Some(err) = &self.error {
            body = body.child(div().mt(px(28.)).t_body().text_color(p.warning).child(err.clone()));
        } else if let Some(data) = &self.detail {
            body = body.child(self.overview(data, cx));
        } else {
            body = body.child(table_empty(text(if self.loading { "loading" } else { "none" }), p));
        }
        body.into_any_element()
    }
}
