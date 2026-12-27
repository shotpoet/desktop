//! Profile：账户资料（头像、用户名、邮箱）、已关联账户、邮件偏好与设备管理

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::account::Device;

use super::parts::*;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, Load};
use crate::theme::{ThemeExt, Typography};
use crate::ui::avatar::{Tone, avatar};
use crate::ui::popup::{Align, BoundsCell, CellMap, Place, Side, popup};
use crate::ui::{account_name, button, dialog, field, icon, switch};

/// 第三方登录方式与品牌名称
const METHODS: [(&str, &str, &str); 3] = [("google", "Google", "google"), ("discord", "Discord", "discord"), ("x", "X", "x")];

#[derive(Clone, PartialEq)]
enum Confirm {
    Disconnect(usize),
    RemoveAll(Option<Rc<()>>),
}

pub struct ProfilePanel {
    store: Entity<AppStore>,
    sign_out: Rc<dyn Fn(&mut App)>,
    name: Entity<InputState>,
    editing: bool,
    confirm: Option<Confirm>,
    pending: bool,
    cells: CellMap,
    remove_all: BoundsCell,
    /// 正在淡出移除的设备
    removing: Vec<String>,
}

impl ProfilePanel {
    pub fn new(store: Entity<AppStore>, sign_out: Rc<dyn Fn(&mut App)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_name(cx),
            _ => {}
        })
        .detach();

        Self {
            store,
            sign_out,
            name,
            editing: false,
            confirm: None,
            pending: false,
            cells: CellMap::default(),
            remove_all: BoundsCell::default(),
            removing: Vec::new(),
        }
    }

    fn display_name(&self, cx: &App) -> String {
        let store = self.store.read(cx);

        account_name(&store.account.name, &store.account.email)
    }

    fn start_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.display_name(cx);

        self.editing = true;
        self.name.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn commit_name(&mut self, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }

        self.editing = false;
        let next: String = self.name.read(cx).value().trim().chars().take(32).collect();
        if !next.is_empty() && next != self.display_name(cx) {
            self.store.update(cx, |store, cx| store.set_name(next, cx));
        }
        cx.notify();
    }

    fn cancel_name(&mut self, cx: &mut Context<Self>) {
        self.editing = false;
        cx.notify();
    }

    fn remove_device(&mut self, device: Device, cx: &mut Context<Self>) {
        self.removing.push(device.key.clone());
        self.store.update(cx, |store, cx| store.remove_device(device, cx));
        cx.notify();
    }
}

fn describe(device: &Device) -> String {
    [
        t(if device.mobile { "account.profile.mobile" } else { "account.profile.desktop" }),
        device.system.clone(),
        device.browser.clone(),
        (if device.mobile { "MOBILE-WEB" } else { "PC-WEB" }).to_owned(),
        device.ip.clone(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" | ")
}

impl Render for ProfilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (profile, image, devices) = {
            let store = self.store.read(cx);

            (store.acct.profile.clone(), store.acct.avatar.clone(), store.acct.devices.clone())
        };
        let email = profile.as_ref().map(|profile| profile.email.clone()).unwrap_or_else(|| self.store.read(cx).account.email.clone());
        let name = self.display_name(cx);
        let newsletter = profile.as_ref().is_some_and(|profile| profile.newsletter);
        let site = self.store.read(cx).client.site().clone();

        let name_field = if self.editing {
            div()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.cancel_name(cx);
                    }
                }))
                .child(field::inline(&self.name, 224., cx))
                .into_any_element()
        } else {
            div()
                .id("name-edit")
                .min_w_0()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .cursor_pointer()
                .text_color(p.primary)
                .child(div().truncate().child(name.clone()))
                .child(icon("edit", 16, p.secondary))
                .on_click(cx.listener(|this, _, window, cx| this.start_name(window, cx)))
                .into_any_element()
        };

        let info = div()
            .child(section_title(t("account.profile.accountInfo"), true, p))
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .child(avatar(52., &name, image, Tone::Tertiary, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .gap(px(4.))
                            .child(div().truncate().t_body_strong().child(name.clone()))
                            .child(div().truncate().t_caption().text_color(p.disabled).child(email.clone())),
                    )
                    .child(
                        button::outline("change-avatar", t("account.profile.changeAvatar"))
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.change_avatar(cx)))),
                    ),
            )
            .child(
                div()
                    .mt(px(16.))
                    .h(px(20.))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .t_body()
                    .child(t("account.profile.userName"))
                    .child(name_field),
            )
            .child(
                div()
                    .mt(px(16.))
                    .h(px(20.))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .t_body()
                    .child(t("account.profile.email"))
                    .child(div().min_w_0().truncate().text_color(p.disabled).child(email)),
            );

        let connections = div().mt(px(48.)).child(section_title(t("account.profile.connections"), true, p)).child(
            div().mt(px(16.)).v_flex().gap(px(16.)).children(METHODS.iter().enumerate().map(|(index, (method, label, icon_name))| {
                let linked = profile.as_ref().and_then(|profile| profile.connections.get(*method).cloned());
                let status = match &linked {
                    Some(name) if !name.is_empty() => name.clone(),
                    Some(_) => t("account.profile.connected"),
                    None => t("account.profile.notConnected"),
                };
                let cell = self.cells.get(method);
                let site = site.clone();

                div()
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(40.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.border)
                            .child(icon(icon_name, 20, p.primary)),
                    )
                    .child(
                        div().flex_1().min_w_0().child(div().t_body_strong().child(*label)).child(
                            div()
                                .mt(px(4.))
                                .truncate()
                                .t_caption()
                                .text_color(if linked.is_some() { p.secondary } else { p.tertiary })
                                .child(status),
                        ),
                    )
                    .child(div().relative().child(cell.track()).child(if linked.is_some() {
                        button::outline(("disconnect", index), t("account.profile.disconnect")).min_w(112.).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.confirm = Some(Confirm::Disconnect(index));
                                this.pending = false;
                                cx.notify();
                            },
                        ))
                    } else {
                        button::outline(("connect", index), t("account.profile.connect")).min_w(112.).on_click(move |_, _, cx| {
                            if let Ok(url) = site.join("/?account=profile") {
                                cx.open_url(url.as_str());
                            }
                        })
                    }))
            })),
        );

        let emails = {
            let store = self.store.clone();

            div().mt(px(48.)).child(section_title(t("account.profile.emails"), true, p)).child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().t_body_strong().child(t("account.profile.newsletter")))
                            .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.profile.newsletterHint"))),
                    )
                    .child(switch::switch("newsletter", newsletter, window, cx, move |next, _, cx| {
                        store.update(cx, |store, cx| store.set_newsletter(next, cx))
                    })),
            )
        };

        let weak = cx.entity().downgrade();
        let device_cols = [Col::Px(100.), Col::Fr(1.), Col::Px(150.)];
        let device_rows: Vec<AnyElement> = match &devices {
            Load::Ready(list) => list
                .iter()
                .map(|device| {
                    let removed = self.removing.contains(&device.key);
                    let device_clone = device.clone();
                    let action = if device.current {
                        div()
                            .h(px(28.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.alpha2)
                            .t_caption()
                            .whitespace_nowrap()
                            .text_color(p.disabled)
                            .child(t("account.profile.currentDevice"))
                            .into_any_element()
                    } else {
                        button::outline(SharedString::from(format!("remove-{}", device.key)), t("account.profile.removeDevice"))
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_device(device_clone.clone(), cx)))
                            .into_any_element()
                    };

                    table_row(
                        &device_cols,
                        vec![
                            div().size(px(8.)).rounded_full().bg(if device.online { p.success } else { p.disabled }).into_any_element(),
                            div().truncate().pr(px(16.)).text_color(p.secondary).child(describe(device)).into_any_element(),
                            div().w_full().flex().justify_end().pr(px(0.)).child(action).into_any_element(),
                        ],
                        p,
                    )
                    .when(removed, |row| row.opacity(0.))
                    .into_any_element()
                })
                .collect(),
            _ => Vec::new(),
        };
        let remove_all = self.remove_all.clone();
        let devices_section = div()
            .mt(px(48.))
            .child(section_title(t("account.profile.devices"), true, p))
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(16.))
                    .child(div().flex_1().min_w_0().child(div().t_body_strong().child(t("account.profile.removeAll"))).child(
                        div().mt(px(8.)).min_h(px(48.)).t_caption().text_color(p.tertiary).child(t("account.profile.removeAllHint")),
                    ))
                    .child(div().relative().child(remove_all.track()).child(
                        button::danger("remove-all", t("account.profile.removeAll")).min_w(162.).on_click(cx.listener(|this, _, _, cx| {
                            let store = this.store.read(cx);
                            this.confirm = Some(Confirm::RemoveAll(store.unsent_agent(cx).then(|| store.agent_exit.clone())));
                            this.pending = false;
                            cx.notify();
                        })),
                    )),
            )
            .child(
                div()
                    .mt(px(16.))
                    .child(table_header(
                        &device_cols,
                        vec![
                            div().child(t("account.profile.onlineStatus")).into_any_element(),
                            div().child(t("account.profile.deviceInfo")).into_any_element(),
                            div().into_any_element(),
                        ],
                        false,
                        p,
                    ))
                    .children(device_rows)
                    .when(devices.failed(), |table| table.child(table_empty(t("account.loadFailed"), p))),
            );

        let overlay = self.confirm.clone().map(|confirm| {
            let (target, title, text, ok) = match &confirm {
                Confirm::Disconnect(index) => {
                    let (method, label, _) = METHODS[*index];
                    let provider = vec![("provider", label.to_owned())];

                    (
                        self.cells.get(method).get(),
                        t_with("account.profile.disconnectTitle", &provider),
                        t_with("account.profile.disconnectDescription", &provider),
                        t("account.profile.disconnect"),
                    )
                }
                Confirm::RemoveAll(hold) => (
                    self.remove_all.get(),
                    t("account.profile.removeAllTitle"),
                    if hold.is_some() {
                        format!("{}\n\n{}", t("account.profile.removeAllDescription"), t("agentExit.warning"))
                    } else {
                        t("account.profile.removeAllDescription")
                    },
                    if hold.is_some() { t("agentExit.remove") } else { t("account.profile.remove") },
                ),
            };
            let cancel = weak.clone();
            let dismiss = weak.clone();
            let accept = weak.clone();
            let card = dialog::popover_confirm(
                p,
                title,
                text,
                ok,
                self.pending,
                move |_, cx| {
                    let _ = cancel.update(cx, |this, cx| {
                        this.confirm = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = accept.update(cx, |this, cx| {
                        let Some(confirm) = this.confirm.take() else { return };
                        match confirm {
                            Confirm::Disconnect(index) => {
                                let (method, label, _) = METHODS[index];
                                this.store.update(cx, |store, cx| store.unlink(method, label, cx));
                            }
                            Confirm::RemoveAll(hold) => {
                                if hold.is_none() && this.store.read(cx).unsent_agent(cx) {
                                    this.confirm = Some(Confirm::RemoveAll(Some(this.store.read(cx).agent_exit.clone())));
                                    cx.notify();
                                    return;
                                }
                                let sign_out = this.sign_out.clone();
                                this.pending = true;
                                this.store.update(cx, |store, cx| store.remove_all_devices(move |cx| sign_out(cx), cx));
                            }
                        }
                        cx.notify();
                    });
                },
            );

            popup(window, cx, target, Place::new(Side::Below, Align::End, 8.), card, move |_, cx| {
                let _ = dismiss.update(cx, |this, cx| {
                    this.confirm = None;
                    cx.notify();
                });
            })
        });

        panel("profile-panel").child(info).child(connections).child(emails).child(devices_section).children(overlay)
    }
}
