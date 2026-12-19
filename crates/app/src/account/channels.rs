//! 自带渠道：本机的执行器与凭证存储状态，渠道列表与新增、编辑、删除；API Key 只存本机钥匙串

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::channels::{Channel, ChannelInput, KeyState, Provider};

use super::mcp::form_card;
use super::ownmodels::OwnModelsSection;
use super::parts::*;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, Load};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView};
use crate::ui::model_icon::model_icon_opt;
use crate::ui::popup::{Align, BoundsCell, CellMap, Place, Side, popup};
use crate::ui::{button, dialog, field, switch, toast};

#[derive(Clone, PartialEq)]
enum Open {
    Form,
    Provider,
    Model,
    Delete(String),
}

struct Form {
    existing: Option<Channel>,
    provider: String,
    model: String,
}

pub struct ChannelsPanel {
    store: Entity<AppStore>,
    own: Entity<OwnModelsSection>,
    open: Option<Open>,
    form: Option<Form>,
    menu: Option<(Entity<MenuView>, Subscription)>,
    cells: CellMap,
    provider_cell: BoundsCell,
    model_cell: BoundsCell,
    name: Entity<InputState>,
    base_url: Entity<InputState>,
    upstream: Entity<InputState>,
    api_key: Entity<InputState>,
    busy: bool,
    error: String,
    holders: std::cell::RefCell<std::collections::HashMap<EntityId, String>>,
    focus_pending: Option<Entity<InputState>>,
}

pub fn key_label(state: KeyState) -> &'static str {
    match state {
        KeyState::Saved => "saved",
        KeyState::Missing => "missing",
        KeyState::Stale => "stale",
    }
}

/// 供应商的显示名称：有译文时用译文，没有时用后端给出的名称
pub fn provider_name(id: &str, providers: &[Provider]) -> String {
    let key = format!("account.channels.providers.{id}");
    let text = t(&key);

    if text == key { providers.iter().find(|item| item.id == id).map_or_else(|| id.to_owned(), |item| item.name.clone()) } else { text }
}

impl ChannelsPanel {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t("account.channels.namePlaceholder")));
        let base_url = cx.new(|cx| InputState::new(window, cx));
        let upstream = cx.new(|cx| InputState::new(window, cx));
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true));

        for input in [name.clone(), base_url.clone(), upstream.clone(), api_key.clone()] {
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                }
            })
            .detach();
        }

        Self {
            own: cx.new(|cx| OwnModelsSection::new(store.clone(), window, cx)),
            store,
            open: None,
            form: None,
            menu: None,
            cells: CellMap::default(),
            provider_cell: BoundsCell::default(),
            model_cell: BoundsCell::default(),
            name,
            base_url,
            upstream,
            api_key,
            busy: false,
            error: String::new(),
            holders: Default::default(),
            focus_pending: None,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.open = None;
            self.menu = None;
            cx.notify();
        }
    }

    fn providers(&self, cx: &App) -> Vec<Provider> {
        self.store.read(cx).acct.providers.ready().cloned().unwrap_or_default()
    }

    fn open_form(&mut self, existing: Option<Channel>, window: &mut Window, cx: &mut Context<Self>) {
        let providers = self.providers(cx);
        let initial = existing
            .as_ref()
            .map(|channel| channel.provider.clone())
            .or_else(|| providers.iter().find(|item| !item.models.is_empty()).or(providers.first()).map(|item| item.id.clone()))
            .unwrap_or_default();
        let model = existing
            .as_ref()
            .map(|channel| channel.model.clone())
            .or_else(|| providers.iter().find(|item| item.id == initial).and_then(|item| item.models.first().map(|model| model.id.clone())))
            .unwrap_or_default();
        let (name, base_url, upstream) = existing
            .as_ref()
            .map_or_else(Default::default, |channel| (channel.name.clone(), channel.base_url.clone(), channel.upstream_model.clone()));

        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.base_url.update(cx, |input, cx| input.set_value(base_url, window, cx));
        self.upstream.update(cx, |input, cx| input.set_value(upstream, window, cx));
        self.api_key.update(cx, |input, cx| input.set_value("", window, cx));
        self.form = Some(Form { existing, provider: initial, model });
        self.focus_pending = Some(self.name.clone());
        self.error.clear();
        self.menu = None;
        self.open = Some(Open::Form);
        cx.notify();
    }

    fn pick_provider(&mut self, id: String, cx: &mut Context<Self>) {
        let providers = self.providers(cx);
        let Some(form) = &mut self.form else { return };
        let models = providers.iter().find(|item| item.id == id).map(|item| item.models.clone()).unwrap_or_default();

        if !models.iter().any(|model| model.id == form.model) {
            form.model = models.first().map(|model| model.id.clone()).unwrap_or_default();
        }
        form.provider = id;
        cx.notify();
    }

    fn open_select(&mut self, which: Open, cx: &mut Context<Self>) {
        let providers = self.providers(cx);
        let Some(form) = &self.form else { return };
        let me = cx.entity().downgrade();
        let (entries, width) = if which == Open::Provider {
            let entries = providers
                .iter()
                .map(|item| {
                    let (me, id) = (me.clone(), item.id.clone());

                    Entry::Item(
                        Item::new(provider_name(&item.id, &providers), move |_, cx| {
                            let _ = me.update(cx, |this, cx| this.pick_provider(id.clone(), cx));
                        })
                        .checked(item.id == form.provider),
                    )
                })
                .collect();

            (entries, self.provider_cell.get().size.width)
        } else {
            let models = providers.iter().find(|item| item.id == form.provider).map(|item| item.models.clone()).unwrap_or_default();
            let store = self.store.clone();
            let entries = models
                .iter()
                .map(|entry| {
                    let (me, id) = (me.clone(), entry.id.clone());
                    let name = store.read(cx).model(&entry.id).map_or_else(|| entry.id.clone(), |model| model.name.clone());

                    let (image, model) = (store.read(cx).images.clone(), store.read(cx).model(&entry.id).cloned());

                    Entry::Item(
                        Item::new(name, move |_, cx| {
                            let _ = me.update(cx, |this, cx| {
                                if let Some(form) = &mut this.form {
                                    form.model = id.clone();
                                }
                                cx.notify();
                            });
                        })
                        .leading(move |p| model_icon_opt(model.as_ref(), &image, p))
                        .checked(entry.id == form.model),
                    )
                })
                .collect();

            (entries, self.model_cell.get().size.width)
        };

        let view = cx.new(|_| MenuView::new(entries, f32::from(width).max(160.)).max_height(320.));
        let subscription = cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            this.open = Some(Open::Form);
            cx.notify();
        });

        self.menu = Some((view, subscription));
        self.open = Some(which);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if self.busy {
            return;
        }

        let providers = self.providers(cx);
        let service = providers.iter().find(|item| item.id == form.provider);
        let name = self.name.read(cx).value().trim().to_owned();
        let base_url = self.base_url.read(cx).value().trim().trim_end_matches('/').to_owned();
        let upstream = self.upstream.read(cx).value().trim().to_owned();
        let key = self.api_key.read(cx).value().trim().to_owned();
        let saved = self.store.read(cx).acct.saved.clone();
        let state = form.existing.as_ref().map(|channel| channel.key_state(&saved));
        let key_required = form.existing.as_ref().is_none_or(|channel| state != Some(KeyState::Saved) || base_url != channel.base_url);
        let takes_upstream = service
            .map_or(form.existing.as_ref().is_some_and(|channel| !channel.upstream_model.is_empty()), |service| service.upstream_model);
        let upstream_required = takes_upstream
            && service.and_then(|service| service.models.iter().find(|model| model.id == form.model)).is_some_and(|model| !model.routed);

        if name.is_empty() || form.model.is_empty() || (upstream_required && upstream.is_empty()) {
            return;
        }
        if key_required && key.is_empty() {
            self.error = t("account.channels.keyRequired");
            return cx.notify();
        }

        let input = ChannelInput {
            name,
            provider: form.provider.clone(),
            model: form.model.clone(),
            base_url,
            upstream_model: if takes_upstream { upstream } else { String::new() },
            enabled: None,
        };
        let existing = form.existing.as_ref().map(|channel| channel.key.clone());
        let adding = existing.is_none();
        let check = service.is_some_and(|service| service.balance);
        let me = cx.entity().downgrade();

        self.busy = true;
        self.error.clear();
        self.store.update(cx, |store, cx| {
            store.save_channel(
                existing,
                input,
                key,
                check,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => {
                                this.open = None;
                                toast::show(cx, t(if adding { "account.channels.added" } else { "account.channels.saved" }), true);
                            }
                            Err(message) => this.error = message,
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn form_card(&self, window: &mut Window, p: Palette, providers: &[Provider], cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;
        let weak = cx.entity().downgrade();
        let service = providers.iter().find(|item| item.id == form.provider);
        let models = service.map(|service| service.models.clone()).unwrap_or_default();
        let entry = models.iter().find(|model| model.id == form.model);
        let takes_upstream = service
            .map_or(form.existing.as_ref().is_some_and(|channel| !channel.upstream_model.is_empty()), |service| service.upstream_model);
        let upstream_required = takes_upstream && entry.is_some_and(|model| !model.routed);
        let saved = self.store.read(cx).acct.saved.clone();
        let state = form.existing.as_ref().map(|channel| channel.key_state(&saved));
        let base_url = self.base_url.read(cx).value().trim().trim_end_matches('/').to_owned();
        let key_required = form.existing.as_ref().is_none_or(|channel| state != Some(KeyState::Saved) || base_url != channel.base_url);
        let model_name = |id: &str| self.store.read(cx).model(id).map_or_else(|| id.to_owned(), |model| model.name.clone());
        let title = form
            .existing
            .as_ref()
            .map_or_else(|| t("account.channels.add"), |channel| t_with("account.channels.editTitle", &[("name", channel.name.clone())]));
        let placeholder = if key_required {
            let key = format!("account.channels.keyFormats.{}", form.provider);
            let text = t(&key);

            if text == key { t("account.channels.apiKeyPlaceholder") } else { text }
        } else {
            t("account.channels.apiKeyKeep")
        };
        let disabled = self.busy
            || self.name.read(cx).value().trim().is_empty()
            || form.model.is_empty()
            || (upstream_required && self.upstream.read(cx).value().trim().is_empty());
        let docs = service.map(|service| service.documentation.clone()).filter(|docs| !docs.is_empty());

        let mut body = div().child(labeled(t("account.channels.name"), field::input(&self.name, window, cx), p));

        match &form.existing {
            Some(channel) => {
                body = body.child(div().mt(px(12.)).t_caption().text_color(p.tertiary).child(format!(
                    "{} · {}",
                    provider_name(&channel.provider, providers),
                    model_name(&channel.model)
                )))
            }
            None => {
                let (a, b) = (weak.clone(), weak.clone());

                body = body
                    .child(labeled(
                        t("account.channels.provider"),
                        div().relative().child(self.provider_cell.track()).child(
                            select_trigger("select-provider", provider_name(&form.provider, providers), false, p).on_click(
                                move |_, _, cx| {
                                    let _ = a.update(cx, |this, cx| this.open_select(Open::Provider, cx));
                                },
                            ),
                        ),
                        p,
                    ))
                    .child(labeled(
                        t("account.channels.model"),
                        div().relative().child(self.model_cell.track()).child(
                            select_trigger(
                                "select-model",
                                if entry.is_some() { model_name(&form.model) } else { t("account.channels.noModels") },
                                models.is_empty(),
                                p,
                            )
                            .when(entry.is_some(), |trigger| {
                                trigger
                                    .child(div().absolute().left(px(16.)).top(px(8.)).child(model_icon_opt(
                                        self.store.read(cx).model(&form.model),
                                        &self.store.read(cx).images,
                                        p,
                                    )))
                                    .pl(px(42.))
                            })
                            .on_click(move |_, _, cx| {
                                let _ = b.update(cx, |this, cx| this.open_select(Open::Model, cx));
                            }),
                        ),
                        p,
                    ));
            }
        }

        body = body.child(
            div()
                .mt(px(12.))
                .child(
                    div()
                        .h_flex()
                        .items_baseline()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().t_caption().text_color(p.secondary).child(t("account.channels.baseUrl")))
                        .children(docs.map(|docs| {
                            div()
                                .id("provider-docs")
                                .t_caption()
                                .text_color(p.tertiary)
                                .cursor_pointer()
                                .hover(|link| link.text_color(p.primary))
                                .child(t("account.channels.documentation"))
                                .on_click(move |_, _, cx| cx.open_url(&docs))
                        })),
                )
                .child(div().mt(px(4.)).child(field::input(&self.base_url, window, cx))),
        );

        if takes_upstream {
            body = body.child(labeled(
                t(if upstream_required { "account.channels.upstreamModel" } else { "account.channels.upstreamModelOptional" }),
                field::input(&self.upstream, window, cx),
                p,
            ));
        }
        body = body.child(labeled(t("account.channels.apiKey"), field::input(&self.api_key, window, cx), p));
        let base_holder = service.map(|service| service.base_url.clone()).unwrap_or_default();

        for (input, text) in [(&self.base_url, base_holder), (&self.api_key, placeholder)] {
            let key = input.entity_id();
            if self.holders.borrow().get(&key) != Some(&text) {
                self.holders.borrow_mut().insert(key, text.clone());
                input.update(cx, |input, cx| input.set_placeholder(text, window, cx));
            }
        }

        let (cancel, save) = (weak.clone(), weak);
        let buttons = vec![
            button::outline("channel-cancel", t("common.cancel"))
                .disabled(self.busy)
                .on_click(move |_, _, cx| {
                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element(),
            button::primary(
                "channel-save",
                t(if form.existing.is_some() { "account.channels.save" } else { "account.channels.addButton" }),
            )
            .disabled(disabled)
            .on_click(move |_, _, cx| {
                let _ = save.update(cx, |this, cx| this.submit(cx));
            })
            .into_any_element(),
        ];

        Some(form_card(p, 384., title, body.into_any_element(), &self.error, buttons).into_any_element())
    }
}

pub fn runner_text(store: &Entity<AppStore>, cx: &App) -> (String, bool) {
    if store.read(cx).local.is_none() {
        return (t("account.channels.runnerStarting"), false);
    }

    (t_with("account.channels.runnerReady", &[("version", env!("CARGO_PKG_VERSION").to_owned())]), false)
}

impl Render for ChannelsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (channels, providers_state, saved, secure) = {
            let store = self.store.read(cx);

            (store.acct.channels.clone(), store.acct.providers.clone(), store.acct.saved.clone(), store.acct.secure)
        };
        let providers = providers_state.ready().cloned().unwrap_or_default();
        let (runner, runner_warning) = runner_text(&self.store, cx);
        let weak = cx.entity().downgrade();
        let add_cell = self.cells.get("add");

        let device = div()
            .child(section_title(t("account.channels.device"), true, p))
            .child(setting(t("account.channels.runner"), runner, runner_warning, None, p))
            .when(!secure, |section| {
                section.child(div().mt(px(24.)).t_caption().text_color(p.warning).child(t("account.channels.noKeyring")))
            });

        let cols = [Col::Fr(1.), Col::Fr(1.3), Col::Px(88.), Col::Px(56.), Col::Px(128.)];
        let mut table = div().mt(px(16.)).child(table_header(
            &cols,
            header_labels(&["account.channels.name", "account.channels.model", "account.channels.apiKey", "account.channels.enabled", ""]),
            false,
            p,
        ));

        match &channels {
            Load::Ready(list) => {
                if list.is_empty() {
                    table = table.child(table_empty(t("account.channels.empty"), p));
                }

                for channel in list {
                    let state = channel.key_state(&saved);
                    let model = self.store.read(cx).model(&channel.model).map_or_else(|| channel.model.clone(), |model| model.name.clone());
                    let (edit_channel, toggle_channel, delete_key) = (channel.clone(), channel.clone(), channel.key.clone());
                    let store = self.store.clone();
                    let edit_cell = self.cells.get(&format!("edit-{}", channel.key));
                    let delete_cell = self.cells.get(&format!("delete-{}", channel.key));
                    let enabled = channel.enabled;

                    table = table.child(table_row(
                        &cols,
                        vec![
                            div()
                                .w_full()
                                .pr(px(16.))
                                .h_flex()
                                .gap(px(8.))
                                .child(div().truncate().flex_shrink_0().max_w(px(160.)).child(channel.name.clone()))
                                .child(div().truncate().text_color(p.tertiary).child(provider_name(&channel.provider, &providers)))
                                .into_any_element(),
                            div()
                                .w_full()
                                .min_w_0()
                                .pr(px(16.))
                                .h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(model_icon_opt(self.store.read(cx).model(&channel.model), &self.store.read(cx).images, p))
                                .child(div().min_w_0().truncate().child(model))
                                .into_any_element(),
                            div()
                                .truncate()
                                .pr(px(16.))
                                .text_color(if state == KeyState::Saved { p.secondary } else { p.warning })
                                .child(t(&format!("account.channels.keys.{}", key_label(state))))
                                .into_any_element(),
                            div()
                                .child(switch::switch(
                                    SharedString::from(format!("channel-on-{}", channel.key)),
                                    enabled,
                                    window,
                                    cx,
                                    move |next, _, cx| store.update(cx, |store, cx| store.toggle_channel(toggle_channel.clone(), next, cx)),
                                ))
                                .into_any_element(),
                            div()
                                .w_full()
                                .h_flex()
                                .justify_end()
                                .gap(px(8.))
                                .pr(px(8.))
                                .child(
                                    div().relative().child(edit_cell.track()).child(
                                        button::outline(SharedString::from(format!("edit-{}", channel.key)), t("account.channels.edit"))
                                            .small()
                                            .disabled(!secure)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_form(Some(edit_channel.clone()), window, cx)
                                            })),
                                    ),
                                )
                                .child(
                                    div().relative().child(delete_cell.track()).child(
                                        button::outline(
                                            SharedString::from(format!("delete-{}", channel.key)),
                                            t("account.channels.delete"),
                                        )
                                        .small()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open = Some(Open::Delete(delete_key.clone()));
                                            cx.notify();
                                        })),
                                    ),
                                )
                                .into_any_element(),
                        ],
                        p,
                    ));
                }
            }
            Load::Failed(_) => table = table.child(table_empty(t("account.loadFailed"), p)),
            _ => {}
        }

        let section = div()
            .mt(px(48.))
            .child(section_title(t("account.channels.title"), true, p))
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().t_body_strong().child(t("account.channels.add")))
                            .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.channels.addHint"))),
                    )
                    .child(
                        div().relative().child(add_cell.track()).child(
                            button::outline("add-channel", t("account.channels.add"))
                                .disabled(!secure || providers_state.ready().is_none())
                                .on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx))),
                        ),
                    ),
            )
            .child(table);

        let overlay = match self.open.clone() {
            None => None,
            Some(Open::Form) | Some(Open::Provider) | Some(Open::Model) => {
                let anchor = self
                    .form
                    .as_ref()
                    .and_then(|form| form.existing.as_ref())
                    .map_or_else(|| add_cell.get(), |channel| self.cells.get(&format!("edit-{}", channel.key)).get());
                let dismiss = weak.clone();
                let card = self.form_card(window, p, &providers, cx);
                let selecting = self.open.clone();
                let menu = self.menu.as_ref().map(|(view, _)| view.clone());
                let target = if selecting == Some(Open::Provider) { self.provider_cell.get() } else { self.model_cell.get() };
                let back = weak.clone();

                card.map(|card| {
                    div()
                        .child(popup(window, cx, anchor, Place::new(Side::Below, Align::End, 8.), card, move |_, cx| {
                            let _ = dismiss.update(cx, |this, cx| this.close(cx));
                        }))
                        .children(menu.map(|view| {
                            popup(window, cx, target, Place::new(Side::Below, Align::Start, 4.).menu(), view, move |_, cx| {
                                let _ = back.update(cx, |this, cx| {
                                    this.menu = None;
                                    this.open = Some(Open::Form);
                                    cx.notify();
                                });
                            })
                        }))
                        .into_any_element()
                })
            }
            Some(Open::Delete(key)) => channels.ready().and_then(|list| list.iter().find(|channel| channel.key == key)).map(|channel| {
                let (cancel, accept, dismiss) = (weak.clone(), weak.clone(), weak.clone());
                let delete_key = key.clone();
                let card = dialog::popover_confirm(
                    p,
                    t_with("account.channels.deleteTitle", &[("name", channel.name.clone())]),
                    t("account.channels.deleteDescription"),
                    t("account.channels.delete"),
                    false,
                    move |_, cx| {
                        let _ = cancel.update(cx, |this, cx| this.close(cx));
                    },
                    move |_, cx| {
                        let _ = accept.update(cx, |this, cx| {
                            this.open = None;
                            this.store.update(cx, |store, cx| store.delete_channel(delete_key.clone(), false, cx));
                            cx.notify();
                        });
                    },
                );

                popup(
                    window,
                    cx,
                    self.cells.get(&format!("delete-{key}")).get(),
                    Place::new(Side::Below, Align::End, 8.),
                    card,
                    move |_, cx| {
                        let _ = dismiss.update(cx, |this, cx| this.close(cx));
                    },
                )
                .into_any_element()
            }),
        };

        if let Some(input) = self.focus_pending.take() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }

        panel("channels-panel").child(device).child(section).child(self.own.clone()).children(overlay)
    }
}
