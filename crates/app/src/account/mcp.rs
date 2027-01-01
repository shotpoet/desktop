//! MCP：服务地址、使用手册与发给 AI Agent 的接入说明，下方为个人访问令牌与已授权的应用

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::mcp::{self, CreatedToken, Grant, Limits};

use super::parts::*;
use crate::i18n::{t, t_with, translate_server};
use crate::store::{AppStore, Load};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::popup::{Align, CellMap, Place, Side, popup};
use crate::ui::{button, dialog, field, switch, toast, tooltip};

/// 积分上限的最大值，与后端一致
const MAX_LIMIT: i64 = 10_000_000;

#[derive(Clone, PartialEq)]
enum Open {
    Create,
    Limits(String),
    Revoke { key: String, app: bool, name: String },
}

pub struct McpPanel {
    store: Entity<AppStore>,
    open: Option<Open>,
    cells: CellMap,
    name: Entity<InputState>,
    call_limit: Entity<InputState>,
    daily_limit: Entity<InputState>,
    server: Entity<InputState>,
    include_canvas: bool,
    created: Option<CreatedToken>,
    busy: bool,
    error: String,
    focus_pending: Option<Entity<InputState>>,
}

fn digits(window: &mut Window, input: &Entity<InputState>, cx: &mut Context<McpPanel>) {
    let value = input.read(cx).value().to_string();
    let clean: String = value.chars().filter(char::is_ascii_digit).take(8).collect();

    if clean != value {
        input.update(cx, |input, cx| input.set_value(clean, window, cx));
    }
}

impl McpPanel {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            if !store.read(cx).mcp_enabled() {
                this.created = None;
                this.include_canvas = false;
                this.open = None;
                this.focus_pending = None;
            }
            cx.notify();
        })
        .detach();

        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t("account.mcp.namePlaceholder")));
        let call_limit = cx.new(|cx| InputState::new(window, cx).placeholder(t("account.mcp.noLimit")));
        let daily_limit = cx.new(|cx| InputState::new(window, cx).placeholder(t("account.mcp.noLimit")));
        let server = cx.new(|cx| InputState::new(window, cx));

        cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.create(cx);
            } else if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        for input in [call_limit.clone(), daily_limit.clone()] {
            cx.subscribe_in(&input.clone(), window, move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => digits(window, &input, cx),
                InputEvent::PressEnter { .. } => this.save_limits(cx),
                _ => {}
            })
            .detach();
        }

        Self {
            store,
            open: None,
            cells: CellMap::default(),
            name,
            call_limit,
            daily_limit,
            server,
            include_canvas: false,
            created: None,
            busy: false,
            error: String::new(),
            focus_pending: None,
        }
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.include_canvas = false;
            self.focus_pending = None;
            self.open = None;
            cx.notify();
        }
    }

    fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.store.read(cx).mcp_enabled() {
            return;
        }
        self.include_canvas = false;
        self.error.clear();
        self.open = Some(Open::Create);
        self.name.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.focus_pending = Some(self.name.clone());
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().chars().take(60).collect::<String>();
        if name.is_empty()
            || self.busy
            || self.open != Some(Open::Create)
            || self.name.read(cx).is_composing()
            || !self.store.read(cx).mcp_enabled()
            || self.store.read(cx).acct.changing_team
        {
            return;
        }

        self.busy = true;
        self.error.clear();
        let me = cx.entity().downgrade();

        self.store.update(cx, |store, cx| {
            store.create_token(
                name,
                self.include_canvas,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(created) => {
                                this.close(cx);
                                this.created = Some(created);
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

    fn set_canvas(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !self.busy && self.open == Some(Open::Create) {
            self.include_canvas = enabled;
            cx.notify();
        }
    }

    fn open_limits(&mut self, grant: &Grant, window: &mut Window, cx: &mut Context<Self>) {
        self.error.clear();
        self.open = Some(Open::Limits(grant.key.clone()));
        self.call_limit
            .update(cx, |input, cx| input.set_value(grant.call_limit.map(|value| value.to_string()).unwrap_or_default(), window, cx));
        self.daily_limit
            .update(cx, |input, cx| input.set_value(grant.daily_limit.map(|value| value.to_string()).unwrap_or_default(), window, cx));
        self.focus_pending = Some(self.call_limit.clone());
        cx.notify();
    }

    fn save_limits(&mut self, cx: &mut Context<Self>) {
        let Some(Open::Limits(key)) = self.open.clone() else { return };
        if self.busy {
            return;
        }

        let parse = |value: String| if value.is_empty() { None } else { value.parse::<i64>().ok() };
        let limits = Limits {
            call_limit: parse(self.call_limit.read(cx).value().to_string()),
            daily_limit: parse(self.daily_limit.read(cx).value().to_string()),
        };

        if [limits.call_limit, limits.daily_limit].into_iter().flatten().any(|value| !(1..=MAX_LIMIT).contains(&value)) {
            self.error = t_with("errors.account.mcpLimit", &[("count", MAX_LIMIT.to_string())]);
            return cx.notify();
        }

        self.busy = true;
        self.error.clear();
        let me = cx.entity().downgrade();

        self.store.update(cx, |store, cx| {
            store.set_limits(
                key,
                limits,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => this.open = None,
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
}

fn limit_text(grant: &Grant) -> String {
    let parts: Vec<String> = [
        grant.call_limit.map(|amount| t_with("account.mcp.perCall", &[("amount", group(amount))])),
        grant.daily_limit.map(|amount| t_with("account.mcp.perDay", &[("amount", group(amount))])),
    ]
    .into_iter()
    .flatten()
    .collect();

    if parts.is_empty() { t("account.mcp.noLimit") } else { parts.join(" · ") }
}

fn canvas_badge(p: Palette) -> Div {
    status_pill(t("account.mcp.canvas"), p).flex_none().bg(p.alpha1).text_color(p.accent)
}

impl Render for McpPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (tokens, apps, client, team) = {
            let store = self.store.read(cx);

            (store.acct.tokens.clone(), store.acct.apps.clone(), store.client.clone(), store.account.workspace.is_some())
        };
        let server = mcp::server_url(&client);
        let guide = mcp::guide_url(&client);
        let weak = cx.entity().downgrade();

        self.server.update(cx, |input, cx| {
            if input.value().as_ref() != server {
                input.set_value(server.clone(), window, cx);
            }
        });

        let prompt_client = client.clone();
        let server_copy = server.clone();
        let intro = div()
            .child(section_title(t("account.mcp.title"), true, p))
            .when(team, |d| d.child(div().mt(px(12.)).t_caption().text_color(p.secondary).child(t("account.mcp.teamScope"))))
            .child(div().mt(px(16.)).t_body_strong().child(t("account.mcp.server")))
            .child(
                div().mt(px(8.)).t_caption().text_color(p.tertiary).child(inline_flow(
                    &t("account.mcp.serverHint"),
                    div()
                        .id("mcp-guide")
                        .text_color(p.primary)
                        .cursor_pointer()
                        .hover(|link| link.opacity(0.7))
                        .child(t("account.mcp.guide"))
                        .on_click(move |_, _, cx| cx.open_url(&guide))
                        .into_any_element(),
                )),
            )
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().text_color(p.tertiary).child(field::input(&self.server, window, cx)))
                    .child(button::outline("copy-server", t("account.mcp.copy")).min_w(88.).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(server_copy.clone()));
                        toast::show(cx, t("account.mcp.serverCopied"), true);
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
                            .child(div().t_body_strong().child(t("account.mcp.agentTitle")))
                            .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.mcp.agentHint"))),
                    )
                    .child(button::outline("copy-prompt", t("account.mcp.copyPrompt")).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(mcp::setup_prompt(&prompt_client, None)));
                        toast::show(cx, t("account.mcp.promptCopied"), true);
                    })),
            );

        let cols = [Col::Fr(1.3), Col::Px(128.), Col::Px(128.), Col::Fr(1.2), Col::Px(80.)];
        let grant_table = |rows: Vec<(Grant, String, bool)>, empty: String, created_label: &str, failed: bool| {
            let mut table = div().mt(px(16.)).child(table_header(
                &cols,
                header_labels(&["account.mcp.name", created_label, "account.mcp.lastUsed", "account.mcp.limits", ""]),
                false,
                p,
            ));

            if rows.is_empty() {
                table = table.child(table_empty(if failed { t("account.loadFailed") } else { empty }, p));
            }

            for (grant, host, app) in rows {
                let key = grant.key.clone();
                let cell = self.cells.get(&format!("limits-{key}"));
                let revoke_cell = self.cells.get(&format!("revoke-{key}"));
                let grant_for_limits = grant.clone();
                let name = grant.name.clone();
                let revoke_key = key.clone();
                let used = grant.used;

                table = table.child(table_row(
                    &cols,
                    vec![
                        div()
                            .id(SharedString::from(format!("grant-{key}")))
                            .min_w_0()
                            .w_full()
                            .pr(px(8.))
                            .v_flex()
                            .gap(px(2.))
                            .tooltip(tooltip::text(if host.is_empty() { grant.name.clone() } else { format!("{} · {host}", grant.name) }))
                            .child(
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(div().min_w_0().truncate().child(grant.name.clone()))
                                    .when(grant.canvas && !host.is_empty(), |d| d.child(canvas_badge(p))),
                            )
                            .when(grant.canvas && host.is_empty(), |d| d.child(div().h_flex().child(canvas_badge(p))))
                            .when(!host.is_empty(), |d| d.child(div().truncate().text_color(p.tertiary).child(host)))
                            .into_any_element(),
                        div().tabular().child(format_datetime(&grant.created_at)).into_any_element(),
                        div()
                            .tabular()
                            .child(grant.last_used_at.as_deref().map_or_else(|| t("account.mcp.never"), format_datetime))
                            .into_any_element(),
                        div()
                            .id(SharedString::from(format!("limits-{key}")))
                            .relative()
                            .min_w_0()
                            .pr(px(16.))
                            .cursor_pointer()
                            .child(cell.track())
                            .child(div().truncate().text_color(p.primary).child(limit_text(&grant)))
                            .children((used > 0).then(|| {
                                div()
                                    .truncate()
                                    .tabular()
                                    .text_color(p.tertiary)
                                    .child(t_with("account.mcp.used", &[("amount", group(used))]))
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_limits(&grant_for_limits, window, cx)))
                            .into_any_element(),
                        div()
                            .relative()
                            .w_full()
                            .child(revoke_cell.track())
                            .child(
                                button::outline(SharedString::from(format!("revoke-{key}")), t("account.mcp.revoke"))
                                    .small()
                                    .fill()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open = Some(Open::Revoke { key: revoke_key.clone(), app, name: name.clone() });
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    ],
                    p,
                ));
            }

            table
        };

        let token_rows = tokens.ready().map(|list| list.iter().map(|grant| (grant.clone(), String::new(), false)).collect::<Vec<_>>());
        let app_rows = apps.ready().map(|list| list.iter().map(|app| (app.grant.clone(), app.host.clone(), true)).collect::<Vec<_>>());

        let created = self.created.as_ref().map(|created| {
            let token = &created.token;
            let copy = token.clone();
            let prompt = created.clone();
            let prompt_client = client.clone();
            let me = weak.clone();

            div()
                .mt(px(16.))
                .p(px(16.))
                .rounded(px(12.))
                .bg(p.background)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .when(created.grant.canvas, |d| d.child(canvas_badge(p)))
                        .child(div().flex_1().min_w_0().t_caption().text_color(p.secondary).child(t("account.mcp.createdHint"))),
                )
                .child(
                    div()
                        .mt(px(12.))
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(36.))
                                .px(px(16.))
                                .flex()
                                .items_center()
                                .rounded(px(12.))
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.border)
                                .t_caption()
                                .text_color(p.primary)
                                .font_family("Menlo")
                                .child(div().truncate().child(token.clone())),
                        )
                        .child(button::primary("token-copy", t("account.mcp.copy")).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            toast::show(cx, t("account.mcp.tokenCopied"), true);
                        }))
                        .child(button::outline("token-prompt", t("account.mcp.copyPrompt")).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(prompt.setup_prompt(&prompt_client)));
                            toast::show(cx, t("account.mcp.promptCopied"), true);
                        }))
                        .child(button::outline("token-done", t("account.mcp.done")).on_click(move |_, _, cx| {
                            let _ = me.update(cx, |this, cx| {
                                this.created = None;
                                cx.notify();
                            });
                        })),
                )
        });

        let create_cell = self.cells.get("create");
        let tokens_section = div()
            .mt(px(48.))
            .child(section_title(t("account.mcp.tokens"), true, p))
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
                            .child(div().t_body_strong().child(t("account.mcp.create")))
                            .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.mcp.createHint"))),
                    )
                    .child(
                        div().relative().child(create_cell.track()).child(
                            button::outline("create-token", t("account.mcp.create"))
                                .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx))),
                        ),
                    ),
            )
            .children(created)
            .child(grant_table(
                token_rows.unwrap_or_default(),
                t("account.mcp.empty"),
                "account.mcp.createdAt",
                matches!(tokens, Load::Failed),
            ));

        let apps_section = div()
            .mt(px(48.))
            .child(section_title(t("account.mcp.apps"), true, p))
            .child(div().mt(px(16.)).t_caption().text_color(p.tertiary).child(t("account.mcp.appsHint")))
            .child(grant_table(
                app_rows.unwrap_or_default(),
                t("account.mcp.appsEmpty"),
                "account.mcp.authorizedAt",
                matches!(apps, Load::Failed),
            ));

        let overlay = self.open.clone().map(|open| {
            let dismiss = weak.clone();
            let close = move |_: &mut Window, cx: &mut App| {
                let _ = dismiss.update(cx, |this, cx| this.close(cx));
            };

            match open {
                Open::Create => {
                    let (me, cancel) = (weak.clone(), weak.clone());
                    let empty = self.name.read(cx).value().trim().is_empty();
                    let scope = t_with("account.mcp.personalScope", &[("site", client.site().host_str().unwrap_or_default().to_owned())]);
                    let toggle = weak.clone();
                    let checked = self.include_canvas;
                    let permission = div()
                        .mt(px(16.))
                        .h_flex()
                        .gap(px(16.))
                        .items_center()
                        .when(self.busy, |d| d.opacity(0.55))
                        .child(
                            div()
                                .id("mcp-canvas-label")
                                .flex_1()
                                .min_w_0()
                                .when(!self.busy, |d| {
                                    d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.set_canvas(!checked, cx)))
                                })
                                .child(div().t_body().child(t("account.mcp.includeCanvas")))
                                .child(div().mt(px(4.)).t_caption().text_color(p.secondary).child(t("account.mcp.includeCanvasHint"))),
                        )
                        .child(switch::switch("mcp-include-canvas", checked, window, cx, move |value, _, cx| {
                            let _ = toggle.update(cx, |this, cx| this.set_canvas(value, cx));
                        }));
                    let card = form_card(
                        p,
                        360.,
                        t("account.mcp.create"),
                        div()
                            .mt(px(8.))
                            .child(div().truncate().t_caption().text_color(p.secondary).child(scope))
                            .child(div().mt(px(12.)).child(field::input(&self.name, window, cx)))
                            .child(permission)
                            .into_any_element(),
                        &self.error,
                        vec![
                            button::outline("create-cancel", t("common.cancel"))
                                .disabled(self.busy)
                                .on_click(move |_, _, cx| {
                                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                                })
                                .into_any_element(),
                            button::primary("create-submit", t("account.mcp.createButton"))
                                .busy(empty || self.busy)
                                .on_click(move |_, _, cx| {
                                    let _ = me.update(cx, |this, cx| this.create(cx));
                                })
                                .into_any_element(),
                        ],
                    );

                    popup(window, cx, create_cell.get(), Place::new(Side::Below, Align::End, 8.), card, close).into_any_element()
                }
                Open::Limits(key) => {
                    let grant = tokens.ready().and_then(|list| list.iter().find(|grant| grant.key == key).cloned()).or_else(|| {
                        apps.ready().and_then(|list| list.iter().find(|app| app.grant.key == key).map(|app| app.grant.clone()))
                    });
                    let used = grant.as_ref().map_or(0, |grant| grant.used);
                    let (me, cancel) = (weak.clone(), weak.clone());
                    let body = div()
                        .child(
                            div()
                                .mt(px(4.))
                                .t_caption()
                                .text_color(p.tertiary)
                                .child(t_with("account.mcp.limitsHint", &[("amount", group(used))])),
                        )
                        .child(
                            div()
                                .mt(px(12.))
                                .child(field_label(t("account.mcp.callLimit"), p))
                                .child(div().mt(px(4.)).child(field::input(&self.call_limit, window, cx))),
                        )
                        .child(
                            div()
                                .mt(px(12.))
                                .child(field_label(t("account.mcp.dailyLimit"), p))
                                .child(div().mt(px(4.)).child(field::input(&self.daily_limit, window, cx))),
                        )
                        .into_any_element();
                    let card = form_card(
                        p,
                        320.,
                        t("account.mcp.limitsTitle"),
                        body,
                        &self.error,
                        vec![
                            button::outline("limits-cancel", t("common.cancel"))
                                .disabled(self.busy)
                                .on_click(move |_, _, cx| {
                                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                                })
                                .into_any_element(),
                            button::primary("limits-save", t("account.mcp.save"))
                                .busy(self.busy)
                                .on_click(move |_, _, cx| {
                                    let _ = me.update(cx, |this, cx| this.save_limits(cx));
                                })
                                .into_any_element(),
                        ],
                    );

                    popup(window, cx, self.cells.get(&format!("limits-{key}")).get(), Place::new(Side::Below, Align::End, 8.), card, close)
                        .into_any_element()
                }
                Open::Revoke { key, app, name } => {
                    let (cancel, accept) = (weak.clone(), weak.clone());
                    let target = self.cells.get(&format!("revoke-{key}")).get();
                    let card = dialog::popover_confirm(
                        p,
                        t_with("account.mcp.revokeTitle", &[("name", name)]),
                        t(if app { "account.mcp.revokeAppDescription" } else { "account.mcp.revokeDescription" }),
                        t("account.mcp.revoke"),
                        false,
                        move |_, cx| {
                            let _ = cancel.update(cx, |this, cx| this.close(cx));
                        },
                        move |_, cx| {
                            let _ = accept.update(cx, |this, cx| {
                                this.open = None;
                                let panel = cx.weak_entity();
                                let id = key.clone();
                                this.store.update(cx, |store, cx| {
                                    store.revoke(
                                        key.clone(),
                                        app,
                                        move |cx| {
                                            let _ = panel.update(cx, |panel, cx| {
                                                if !app && panel.created.as_ref().is_some_and(|token| token.grant.key == id) {
                                                    panel.created = None;
                                                    cx.notify();
                                                }
                                            });
                                        },
                                        cx,
                                    )
                                });
                                cx.notify();
                            });
                        },
                    );

                    popup(window, cx, target, Place::new(Side::Below, Align::End, 8.), card, close).into_any_element()
                }
            }
        });

        if let Some(input) = self.focus_pending.take() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }

        panel("mcp-panel").child(intro).child(tokens_section).child(apps_section).children(overlay)
    }
}

/// 表单弹层：标题、内容、错误说明与右对齐的按钮
pub(super) fn form_card(
    p: Palette,
    width: f32,
    title: String,
    body: AnyElement,
    error: &str,
    buttons: Vec<AnyElement>,
) -> impl IntoElement {
    div()
        .w(px(width))
        .p(px(16.))
        .rounded(px(20.))
        .bg(p.surface)
        .shadow(p.popover())
        .text_color(p.primary)
        .child(div().t_body_strong().child(title))
        .child(body)
        .when(!error.is_empty(), |card| card.child(div().mt(px(8.)).t_caption().text_color(p.warning).child(translate_server(error))))
        .child(div().mt(px(16.)).h_flex().justify_end().gap(px(8.)).children(buttons))
}
