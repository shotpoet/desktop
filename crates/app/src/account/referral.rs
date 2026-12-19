//! Referral：邀请说明与邀请链接，下方为邀请记录

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::parts::*;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, Load};
use crate::theme::{ThemeExt, Typography};
use crate::ui::{button, field, icon, toast};

pub struct ReferralPanel {
    store: Entity<AppStore>,
    page: u32,
    code: Entity<InputState>,
    editing: bool,
    saving: bool,
    link: Entity<InputState>,
}

impl ReferralPanel {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let code = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&code, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.save_code(true, window, cx),
            InputEvent::Blur => this.save_code(false, window, cx),
            InputEvent::Change => this.filter_code(window, cx),
            _ => {}
        })
        .detach();

        let link = cx.new(|cx| InputState::new(window, cx));

        Self { store, page: 1, code, editing: false, saving: false, link }
    }

    pub fn reset(&mut self) {
        self.page = 1;
        self.editing = false;
    }

    fn set_page(&mut self, page: u32, cx: &mut Context<Self>) {
        self.page = page;
        self.store.update(cx, |store, cx| store.load_referral(page, cx));
    }

    fn current_code(&self, cx: &App) -> String {
        self.store.read(cx).acct.referral.ready().map(|referral| referral.code.clone()).unwrap_or_default()
    }

    /// 邀请码只能输入字母与数字，最多 20 位
    fn filter_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.code.read(cx).value().to_string();
        let clean: String = value.chars().filter(char::is_ascii_alphanumeric).take(20).collect();

        if clean != value {
            self.code.update(cx, |input, cx| input.set_value(clean, window, cx));
        }
    }

    fn start_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.current_code(cx);

        self.editing = true;
        self.code.update(cx, |input, cx| {
            input.set_value(code, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn save_code(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing || self.saving {
            return;
        }

        let draft = self.code.read(cx).value().to_string();
        if draft.is_empty() || draft == self.current_code(cx) {
            self.editing = false;
            return cx.notify();
        }
        if draft.len() < 4 {
            toast::error(cx, t("errors.account.inviteCodeFormat"));
            if keep {
                self.code.update(cx, |input, cx| input.focus(window, cx));
            } else {
                self.editing = false;
            }
            return cx.notify();
        }

        self.saving = true;
        let me = cx.entity().downgrade();

        self.store.update(cx, |store, cx| {
            store.save_invite_code(
                draft,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.saving = false;
                        this.editing = false;
                        match result {
                            Ok(_) => toast::show(cx, t("account.referral.codeSaved"), true),
                            Err(message) => toast::error(cx, message),
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }
}

impl Render for ReferralPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (referral, site) = {
            let store = self.store.read(cx);

            (store.acct.referral.clone(), store.client.site().clone())
        };

        let Load::Ready(data) = referral else {
            return panel("referral-panel").children(referral_failed(&self.store, p, cx)).into_any_element();
        };

        let link = format!("{}/invite/{}", site.as_str().trim_end_matches('/'), data.code);
        let rules = if data.enabled {
            [
                t_with(
                    "account.referral.rules.payment",
                    &[
                        ("count", data.delay_days.to_string()),
                        ("amount", format!("US${}", crate::ui::number::decimal(data.minimum_payment as f64 / 100., 2))),
                        ("credits", group(data.reward)),
                    ],
                ),
                t("account.referral.rules.models"),
                if data.valid_days > 0 {
                    t_with("account.referral.rules.expiry", &[("count", data.valid_days.to_string())])
                } else {
                    String::new()
                },
                t_with("account.referral.rules.limit", &[("count", data.monthly_limit.to_string())]),
                if data.gift_eligible { String::new() } else { t("account.referral.rules.gift") },
            ]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(&t("account.referral.rules.separator"))
        } else {
            t("account.referral.rules.paused")
        };

        self.link.update(cx, |input, cx| {
            if input.value().as_ref() != link {
                input.set_value(link.clone(), window, cx);
            }
        });

        let code_field = if self.editing {
            div().when(self.saving, |field| field.opacity(0.6)).child(field::inline(&self.code, 224., cx)).into_any_element()
        } else {
            div()
                .id("code-edit")
                .h(px(20.))
                .min_w_0()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .t_body()
                .cursor_pointer()
                .child(div().truncate().child(data.code.clone()))
                .child(icon("edit", 16, p.secondary))
                .on_click(cx.listener(|this, _, window, cx| this.start_code(window, cx)))
                .into_any_element()
        };

        let cols = [Col::Fr(2.), Col::Fr(1.4), Col::Fr(1.), Col::Fr(1.)];
        let mut history = div().mt(px(24.)).child(section_title(t("account.referral.history"), true, p));
        if data.total == 0 {
            history = history.child(div().mt(px(16.)).child(table_empty(t("account.referral.empty"), p)));
        } else {
            let mut table = div().mt(px(16.)).child(table_header(
                &cols,
                header_labels(&["account.referral.friend", "account.referral.joined", "common.status", "account.referral.reward"]),
                true,
                p,
            ));

            for invitee in &data.items {
                let status = match invitee.status.as_str() {
                    "pending" => "pending",
                    "revoked" => "revoked",
                    "budget_exhausted" => "budgetExhausted",
                    "ineligible" => "ineligible",
                    _ if invitee.reward > 0 => "rewarded",
                    _ => "signedUp",
                };

                table = table.child(table_row(
                    &cols,
                    vec![
                        div().truncate().pr(px(16.)).child(invitee.email.clone()).into_any_element(),
                        div().tabular().child(format_datetime(&invitee.joined_at)).into_any_element(),
                        div()
                            .child(div().flex().child(status_pill(t(&format!("account.referral.status.{status}")), p)))
                            .children(
                                (invitee.status == "pending")
                                    .then(|| {
                                        invitee.due_at.as_deref().map(|due| div().mt(px(4.)).text_color(p.tertiary).child(format_date(due)))
                                    })
                                    .flatten(),
                            )
                            .into_any_element(),
                        div()
                            .tabular()
                            .child(if invitee.reward > 0 && invitee.status != "revoked" {
                                format!("+{}", group(invitee.reward))
                            } else {
                                "-".to_owned()
                            })
                            .into_any_element(),
                    ],
                    p,
                ));
            }

            let me = cx.entity().downgrade();
            history = history.child(table).children(pagination(
                self.page,
                data.total,
                8,
                std::rc::Rc::new(move |page, _, cx| {
                    let _ = me.update(cx, |this, cx| this.set_page(page, cx));
                }),
                p,
            ));
        }

        let link_text = link.clone();

        panel("referral-panel")
            .child(
                div()
                    .child(section_title(t("account.tabs.referral"), true, p))
                    .child(div().mt(px(16.)).t_body_strong().child(t("account.referral.headline")))
                    .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(rules))
                    .child(div().mt(px(24.)).t_body_strong().child(t("account.referral.link")))
                    .child(
                        div()
                            .mt(px(8.))
                            .h_flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().text_color(p.tertiary).child(field::input(&self.link, window, cx)))
                            .child(button::outline("copy-link", t("account.referral.copy")).min_w(88.).on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(link_text.clone()));
                                toast::show(cx, t("account.referral.copied"), true);
                            })),
                    )
                    .child(
                        div()
                            .mt(px(24.))
                            .h_flex()
                            .items_center()
                            .gap(px(16.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().t_body_strong().child(t("account.referral.code")))
                                    .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.referral.codeHint"))),
                            )
                            .child(code_field),
                    ),
            )
            .child(history)
            .into_any_element()
    }
}

fn referral_failed(store: &Entity<AppStore>, p: crate::theme::Palette, cx: &App) -> Option<Div> {
    store.read(cx).acct.referral.failed().then(|| table_empty(t("account.loadFailed"), p))
}
