//! Usage：积分余额、积分明细（批次）与积分流水，兑换礼品卡与导出流水

use chrono::{Datelike, Local, TimeZone};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::billing::{CreditLot, CreditLots, LOG_KINDS, LogFilter, MAX_EXPORT};

use super::parts::*;
use crate::i18n::{self, t, t_with, translate_server};
use crate::store::{AppStore, Load};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView};
use crate::ui::popup::{Align, BoundsCell, CellMap, Place, Side, popup};
use crate::ui::{button, field, icon};

mod members;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Period {
    All,
    Days7,
    Days30,
    Days90,
    ThisMonth,
    LastMonth,
}

impl Period {
    const ALL: [Period; 6] = [Period::All, Period::Days7, Period::Days30, Period::Days90, Period::ThisMonth, Period::LastMonth];

    fn key(self) -> &'static str {
        match self {
            Period::All => "all",
            Period::Days7 => "7d",
            Period::Days30 => "30d",
            Period::Days90 => "90d",
            Period::ThisMonth => "thisMonth",
            Period::LastMonth => "lastMonth",
        }
    }

    /// 起止时间（含起、不含止），按本地时区的自然日与自然月计算
    fn range(self) -> Option<(String, String)> {
        let now = Local::now();
        let midnight = |year: i32, month: u32, day: u32| Local.with_ymd_and_hms(year, month, day, 0, 0, 0).single();
        let today = now.date_naive();
        let days = |count: i64| {
            let from = today - chrono::Duration::days(count - 1);
            let to = today + chrono::Duration::days(1);

            Some((midnight(from.year(), from.month(), from.day())?, midnight(to.year(), to.month(), to.day())?))
        };
        let (from, to) = match self {
            Period::All => return None,
            Period::Days7 => days(7)?,
            Period::Days30 => days(30)?,
            Period::Days90 => days(90)?,
            Period::ThisMonth => {
                let (next_year, next_month) = if now.month() == 12 { (now.year() + 1, 1) } else { (now.year(), now.month() + 1) };

                (midnight(now.year(), now.month(), 1)?, midnight(next_year, next_month, 1)?)
            }
            Period::LastMonth => {
                let (year, month) = if now.month() == 1 { (now.year() - 1, 12) } else { (now.year(), now.month() - 1) };

                (midnight(year, month, 1)?, midnight(now.year(), now.month(), 1)?)
            }
        };

        Some((from.to_utc().to_rfc3339(), to.to_utc().to_rfc3339()))
    }
}

/// 积分明细默认列出的行数
const LOT_ROWS: usize = 5;

#[derive(Clone, Copy, PartialEq)]
enum Open {
    Member,
    Kind,
    Period,
    Redeem,
    Scope(usize),
}

pub struct UsagePanel {
    store: Entity<AppStore>,
    page: u32,
    member: Option<(String, String)>,
    kind: String,
    period: Period,
    expanded: bool,
    exporting: bool,
    open: Option<Open>,
    menu: Option<(Entity<MenuView>, Subscription)>,
    member_cell: BoundsCell,
    kind_cell: BoundsCell,
    period_cell: BoundsCell,
    redeem_cell: BoundsCell,
    scope_cells: CellMap,
    code: Entity<InputState>,
    redeem_busy: bool,
    redeem_error: String,
    /// 弹层出现后要聚焦的输入框
    focus_pending: Option<Entity<InputState>>,
}

impl UsagePanel {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            if !store.read(cx).can_manage_billing() {
                this.member = None;
                this.open = None;
                this.menu = None;
                this.focus_pending = None;
            }
            cx.notify();
        })
        .detach();

        let code = cx.new(|cx| InputState::new(window, cx).placeholder("SP-XXXXX-XXXXX-XXXXX-XXXXX-XXXXXX"));
        cx.subscribe_in(&code, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.redeem(cx);
            }
        })
        .detach();

        Self {
            store,
            page: 1,
            member: None,
            kind: String::new(),
            period: Period::All,
            expanded: false,
            exporting: false,
            open: None,
            menu: None,
            member_cell: BoundsCell::default(),
            kind_cell: BoundsCell::default(),
            period_cell: BoundsCell::default(),
            redeem_cell: BoundsCell::default(),
            scope_cells: CellMap::default(),
            code,
            redeem_busy: false,
            redeem_error: String::new(),
            focus_pending: None,
        }
    }

    fn filter(&self) -> LogFilter {
        let range = self.period.range();

        LogFilter {
            kind: (!self.kind.is_empty()).then(|| self.kind.clone()),
            from: range.as_ref().map(|range| range.0.clone()),
            to: range.map(|range| range.1),
            member: self.member.as_ref().map(|(key, _)| key.clone()),
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (page, filter) = (self.page, self.filter());

        self.store.update(cx, |store, cx| store.load_logs(page, filter, cx));
    }

    /// 进入分页时回到第一页并重新读取
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.page = 1;
        self.member = None;
        self.expanded = false;
        self.open = None;
        self.menu = None;
        self.load(cx);
    }

    fn set_page(&mut self, page: u32, cx: &mut Context<Self>) {
        self.page = page;
        self.load(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.menu = None;
        cx.notify();
    }

    fn open_menu(&mut self, which: Open, entries: Vec<Entry>, width: f32, cx: &mut Context<Self>) {
        if self.open == Some(which) {
            return self.close(cx);
        }

        let view = cx.new(|_| MenuView::new(entries, width));
        let subscription = cx.subscribe(&view, |this, _, _: &MenuEvent, cx| this.close(cx));

        self.open = Some(which);
        self.menu = Some((view, subscription));
        cx.notify();
    }

    fn open_kind_menu(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let mut entries = Vec::new();

        for kind in std::iter::once("").chain(LOG_KINDS.iter().copied()) {
            let me = me.clone();
            let label = if kind.is_empty() { t("account.usage.all") } else { t(&format!("account.usage.kinds.{kind}")) };

            entries.push(Entry::Item(
                Item::new(label, move |_, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.kind = kind.to_owned();
                        this.page = 1;
                        this.load(cx);
                    });
                })
                .checked(self.kind == kind),
            ));
        }

        self.open_menu(Open::Kind, entries, 196., cx);
    }

    fn open_period_menu(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let entries = Period::ALL
            .into_iter()
            .map(|period| {
                let me = me.clone();

                Entry::Item(
                    Item::new(t(&format!("account.usage.periods.{}", period.key())), move |_, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.period = period;
                            this.page = 1;
                            this.load(cx);
                        });
                    })
                    .checked(self.period == period),
                )
            })
            .collect();

        self.open_menu(Open::Period, entries, 196., cx);
    }

    fn open_redeem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.redeem_busy {
            return;
        }
        if self.open == Some(Open::Redeem) {
            return self.close(cx);
        }

        self.open = Some(Open::Redeem);
        self.menu = None;
        self.redeem_error.clear();
        self.code.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.focus_pending = Some(self.code.clone());
        cx.notify();
    }

    fn redeem(&mut self, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().to_string();
        if code.trim().is_empty() || self.redeem_busy {
            return;
        }

        self.redeem_busy = true;
        self.redeem_error.clear();
        let me = cx.entity().downgrade();

        self.store.update(cx, |store, cx| {
            store.redeem(
                code,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.redeem_busy = false;
                        match result {
                            Ok(()) => {
                                this.open = None;
                                this.kind.clear();
                                this.member = None;
                                this.period = Period::All;
                                this.page = 1;
                                this.load(cx);
                            }
                            Err(message) => this.redeem_error = message,
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let total = self.store.read(cx).acct.logs.ready().map_or(0, |page| page.total);
        if total > MAX_EXPORT as i64 {
            crate::ui::toast::error(cx, t_with("errors.account.exportLimit", &[("count", MAX_EXPORT.to_string())]));
            return;
        }

        self.exporting = true;
        let me = cx.entity().downgrade();
        let filter = self.filter();
        let store = self.store.clone();
        let models = store.read(cx).acct.models.clone();
        let team = store.read(cx).account.workspace.is_some();

        store.update(cx, |store, cx| {
            store.export_logs(
                filter,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.exporting = false;
                        cx.notify();
                    });

                    match result {
                        Ok(items) => {
                            let mut headers = vec![
                                t_with("account.usage.exportDate", &[("zone", utc_offset())]),
                                t("common.type"),
                                t("account.usage.detail"),
                                t("common.model"),
                                t("account.usage.change"),
                                t("account.usage.refunded"),
                                t("account.usage.spent"),
                                t("account.usage.balanceAfter"),
                            ];
                            if team {
                                headers.insert(4, t("account.usage.member"));
                                headers.insert(5, t("account.usage.memberEmail"));
                            }
                            let mut text = String::from('\u{feff}');
                            text.push_str(&headers.iter().map(|header| csv_cell(header)).collect::<Vec<_>>().join(","));

                            for item in items {
                                let charge = item.kind == "charge";
                                let model = models
                                    .iter()
                                    .find(|model| model.id == item.model)
                                    .map_or_else(|| item.model.clone(), |model| model.name.clone());
                                let mut row = vec![
                                    csv_cell(&format_seconds(&item.created_at)),
                                    csv_cell(&if LOG_KINDS.contains(&item.kind.as_str()) {
                                        t(&format!("account.usage.kinds.{}", item.kind))
                                    } else {
                                        item.kind.clone()
                                    }),
                                    csv_cell(&log_detail(&item.kind, &item.title, item.transcription)),
                                    csv_cell(&model),
                                    item.amount.to_string(),
                                    if charge { item.refunded.to_string() } else { String::new() },
                                    if charge { (item.amount + item.refunded).to_string() } else { String::new() },
                                    item.balance.to_string(),
                                ];
                                if team {
                                    let member = item.member.as_ref();
                                    row.insert(4, csv_cell(member.map_or("", |member| &member.name)));
                                    row.insert(5, csv_cell(member.map_or("", |member| &member.email)));
                                }
                                text.push_str("\r\n");
                                text.push_str(&row.join(","));
                            }

                            save_file(cx, &format!("shotpoet-credit-history-{}.csv", Local::now().format("%Y%m%d")), text.into_bytes());
                        }
                        Err(message) => crate::ui::toast::error(cx, message),
                    }
                },
                cx,
            )
        });
        cx.notify();
    }
}

/// CSV 单元格：含逗号、引号或换行时加引号，以 `=`、`+`、`-`、`@` 开头的文字前加单引号，避免表格软件当作公式
fn csv_cell(value: &str) -> String {
    let text = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{value}") } else { value.to_owned() };

    if text.contains([',', '"', '\r', '\n']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

/// 流水的说明：生成标题，语音识别与其他类型为固定说明
fn log_detail(kind: &str, title: &str, transcription: bool) -> String {
    if !title.is_empty() {
        return title.to_owned();
    }
    if transcription {
        return t(if kind == "refund" { "account.usage.details.transcriptionRefund" } else { "account.usage.details.transcription" });
    }

    if LOG_KINDS.contains(&kind) { t(&format!("account.usage.details.{kind}")) } else { String::new() }
}

impl Render for UsagePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (credits, lots, logs, models, site, team) = {
            let store = self.store.read(cx);

            (
                store.generation_balance(),
                store.acct.lots.clone(),
                store.acct.logs.clone(),
                store.acct.models.clone(),
                store.client.site().clone(),
                store.account.workspace.is_some() && store.can_manage_billing(),
            )
        };
        let weak = cx.entity().downgrade();
        let model_name = |id: &str| models.iter().find(|model| model.id == id).map(|model| model.name.clone()).unwrap_or_default();
        let filtered = !self.kind.is_empty() || self.period != Period::All || self.member.is_some();

        let top = div().child(div().mb(px(8.)).t_caption().text_color(p.secondary).child(t("account.usage.balance"))).child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(28.))
                        .line_height(px(36.))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular()
                        .child(icon("credit-solid", 16, p.primary))
                        .child(group(crate::ui::motion::tween_int(window, "usage-credits", credits))),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().relative().child(self.redeem_cell.track()).child(
                                button::outline("redeem", t("account.usage.redeemCode"))
                                    .on_click(cx.listener(|this, _, window, cx| this.open_redeem(window, cx))),
                            ),
                        )
                        .child(button::dark("buy-credit", t("nav.buyCredit")).on_click(move |_, _, cx| {
                            if let Ok(url) = site.join("/pricing") {
                                cx.open_url(url.as_str());
                            }
                        })),
                ),
        );

        let lots_block = lots.ready().map(|lots| {
            let summary = div()
                .mt(px(16.))
                .t_body()
                .tabular()
                .text_color(p.secondary)
                .when(lots.frozen > 0, |block| {
                    block.child(
                        div()
                            .mb(px(16.))
                            .t_caption()
                            .child(t_with("account.usage.onHold", &[("available", group(lots.available)), ("frozen", group(lots.frozen))])),
                    )
                })
                .child(div().h_flex().flex_wrap().gap_x(px(16.)).gap_y(px(8.)).t_caption().text_color(p.secondary).children(
                    [("account.usage.general", lots.general), ("account.usage.free", lots.restricted)].map(|(label, value)| {
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(t(label))
                            .child(icon("credit-solid", 12, p.secondary))
                            .child(div().t_caption_strong().text_color(p.primary).child(group(value)))
                    }),
                ));

            div().child(summary).child(self.lot_table(lots, &models, p, cx))
        });

        let history_head = div()
            .mt(px(16.))
            .pt(px(16.))
            .border_t_1()
            .border_color(p.alpha2)
            .h_flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .child(section_title(t("account.usage.history"), false, p).w_auto())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().relative().child(self.period_cell.track()).child(
                            div()
                                .id("period-filter")
                                .h(px(28.))
                                .pl(px(12.))
                                .pr(px(8.))
                                .h_flex()
                                .items_center()
                                .gap(px(2.))
                                .rounded(px(9.))
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.border)
                                .t_caption()
                                .cursor_pointer()
                                .hover(|item| item.border_color(p.border_strong))
                                .child(t(&format!("account.usage.periods.{}", self.period.key())))
                                .child(icon("chevron-down", 16, p.tertiary))
                                .on_click(cx.listener(|this, _, _, cx| this.open_period_menu(cx))),
                        ),
                    )
                    .child(
                        button::outline("export", t(if self.exporting { "account.usage.exporting" } else { "account.usage.export" }))
                            .small()
                            .icon("download")
                            .busy(self.exporting)
                            .disabled(self.exporting || logs.ready().is_none_or(|page| page.total == 0))
                            .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                    ),
            );

        let cols: &[Col] = if team {
            &[Col::Fr(200.), Col::Fr(110.), Col::Fr(96.), Col::Fr(140.), Col::Fr(70.)]
        } else {
            &[Col::Fr(253.), Col::Fr(109.), Col::Fr(154.), Col::Fr(60.)]
        };
        let kind_label = if self.kind.is_empty() { t("account.usage.all") } else { t(&format!("account.usage.kinds.{}", self.kind)) };
        let mut labels = vec![
            div().child(t("account.usage.detail")).into_any_element(),
            div()
                .child(
                    filter_trigger("kind-filter", kind_label, self.open == Some(Open::Kind), &self.kind_cell, p)
                        .on_click(cx.listener(|this, _, _, cx| this.open_kind_menu(cx))),
                )
                .into_any_element(),
            div().child(t("common.date")).into_any_element(),
            div().child(t("account.usage.change")).into_any_element(),
        ];
        if team {
            let label = self.member.as_ref().map_or_else(|| t("account.usage.member"), |(_, name)| name.clone());
            let trigger = filter_trigger("member-filter", label, self.open == Some(Open::Member), &self.member_cell, p)
                .on_click(cx.listener(|this, _, _, cx| this.open_member_menu(cx)));
            labels.insert(1, trigger.into_any_element());
        }
        let header = table_header(cols, labels, true, p);

        let mut table = div().mt(px(16.)).child(header);
        let mut pager = None;

        match &logs {
            Load::Ready(page) => {
                for (index, item) in page.items.iter().enumerate() {
                    let known = LOG_KINDS.contains(&item.kind.as_str());
                    let model = model_name(&item.model);
                    let positive = item.amount > 0;

                    let mut cells = vec![
                        div()
                            .w_full()
                            .pr(px(16.))
                            .child(div().truncate().child(log_detail(&item.kind, &item.title, item.transcription)))
                            .children((!model.is_empty()).then(|| div().truncate().text_color(p.tertiary).child(model)))
                            .into_any_element(),
                        div()
                            .truncate()
                            .pr(px(16.))
                            .child(if known { t(&format!("account.usage.kinds.{}", item.kind)) } else { String::new() })
                            .into_any_element(),
                        div().tabular().child(format_datetime(&item.created_at)).into_any_element(),
                        div()
                            .tabular()
                            .child(div().text_color(if positive { p.accent } else { p.primary }).child(if positive {
                                format!("+{}", group(item.amount))
                            } else {
                                group(item.amount)
                            }))
                            .children((item.kind == "charge" && item.refunded > 0).then(|| {
                                div()
                                    .whitespace_nowrap()
                                    .text_color(p.tertiary)
                                    .child(t_with("account.usage.net", &[("amount", group(item.amount + item.refunded))]))
                            }))
                            .into_any_element(),
                    ];
                    if team {
                        cells.insert(1, members::cell(index, item.member.as_ref()));
                    }
                    table = table.child(table_row(cols, cells, p));
                }

                if page.items.is_empty() {
                    let text = if !self.kind.is_empty() && self.period == Period::All && self.member.is_none() {
                        t("account.usage.emptyKind")
                    } else if filtered {
                        t("account.usage.emptyFiltered")
                    } else {
                        t("account.usage.empty")
                    };
                    table = table.child(table_empty(text, p));
                }

                let me = weak.clone();
                pager = pagination(
                    self.page,
                    page.total,
                    page.page_size,
                    std::rc::Rc::new(move |page, _, cx| {
                        let _ = me.update(cx, |this, cx| this.set_page(page, cx));
                    }),
                    p,
                );
            }
            Load::Failed => table = table.child(table_empty(t("account.loadFailed"), p)),
            _ => {}
        }

        // 弹层：筛选菜单、兑换与免费积分的适用模型
        let overlay = match self.open {
            Some(Open::Member | Open::Kind | Open::Period) => self.menu.as_ref().map(|(view, _)| {
                let (target, place) = if self.open == Some(Open::Member) {
                    (self.member_cell.get(), Place::new(Side::Below, Align::Start, 4.).menu())
                } else if self.open == Some(Open::Kind) {
                    (self.kind_cell.get(), Place::new(Side::Below, Align::Start, 4.).menu())
                } else {
                    (self.period_cell.get(), Place::new(Side::Below, Align::End, 4.).menu())
                };
                let me = weak.clone();

                popup(window, cx, target, place, view.clone(), move |_, cx| {
                    let _ = me.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element()
            }),
            Some(Open::Redeem) => {
                let me = weak.clone();
                let dismiss = weak.clone();
                let cancel = weak.clone();
                let empty = self.code.read(cx).value().trim().is_empty();
                let card = div()
                    .w(px(320.))
                    .p(px(16.))
                    .rounded(px(20.))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .text_color(p.primary)
                    .child(div().t_body_strong().child(t("account.usage.redeemCode")))
                    .child(div().mt(px(12.)).child(field::input(&self.code, window, cx)))
                    .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("gifts.redeemHint")))
                    .when(!self.redeem_error.is_empty(), |card| {
                        card.child(div().mt(px(8.)).t_caption().text_color(p.warning).child(translate_server(&self.redeem_error)))
                    })
                    .child(
                        div()
                            .mt(px(16.))
                            .h_flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button::outline("redeem-cancel", t("common.cancel")).disabled(self.redeem_busy).on_click(
                                move |_, _, cx| {
                                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                                },
                            ))
                            .child(
                                button::primary("redeem-submit", t(if self.redeem_busy { "gifts.redeeming" } else { "gifts.redeem" }))
                                    .disabled(empty || self.redeem_busy)
                                    .on_click(move |_, _, cx| {
                                        let _ = me.update(cx, |this, cx| this.redeem(cx));
                                    }),
                            ),
                    );

                Some(
                    popup(window, cx, self.redeem_cell.get(), Place::new(Side::Below, Align::End, 8.), card, move |_, cx| {
                        let _ = dismiss.update(cx, |this, cx| {
                            if !this.redeem_busy {
                                this.close(cx);
                            }
                        });
                    })
                    .into_any_element(),
                )
            }
            Some(Open::Scope(index)) => lots.ready().and_then(|lots| {
                let lot = lots.lots.get(index)?;
                let me = weak.clone();
                let card = scope_card(lot, &models, p);

                Some(
                    popup(
                        window,
                        cx,
                        self.scope_cells.get(&index.to_string()).get(),
                        Place::new(Side::Below, Align::Start, 4.),
                        card,
                        move |_, cx| {
                            let _ = me.update(cx, |this, cx| this.close(cx));
                        },
                    )
                    .into_any_element(),
                )
            }),
            None => None,
        };

        if let Some(input) = self.focus_pending.take() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }

        panel("usage-panel").child(top).children(lots_block).child(history_head).child(table).children(pager).children(overlay)
    }
}

impl UsagePanel {
    /// Credit Details：每行一个批次，不在任何批次中的余额作为「其他」列在最后；超过 5 行时先列 5 行，下方的 View all 展开其余各行
    fn lot_table(
        &self,
        lots: &CreditLots,
        models: &[shotpoet_core::api::models::Model],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        enum Row<'a> {
            Lot(usize, &'a CreditLot),
            Other(i64),
        }

        let cols = [Col::Fr(152.), Col::Fr(144.), Col::Fr(104.), Col::Fr(92.), Col::Fr(92.)];
        let mut rows: Vec<Row> = lots.lots.iter().enumerate().map(|(index, lot)| Row::Lot(index, lot)).collect();
        if lots.other > 0 {
            rows.push(Row::Other(lots.other));
        }
        let total = rows.len();
        let shown = if self.expanded { total } else { total.min(LOT_ROWS) };
        let never = t("account.usage.lots.never");

        let header = table_header(
            &cols,
            ["source", "scope", "amount", "grantedAt", "expiresAt"]
                .into_iter()
                .map(|key| div().child(t(&format!("account.usage.lots.{key}"))).into_any_element())
                .collect(),
            true,
            p,
        );
        let mut table = div().mt(px(16.)).child(header);

        for row in rows.into_iter().take(shown) {
            table = table.child(match row {
                Row::Other(amount) => table_row(
                    &cols,
                    vec![
                        div().truncate().pr(px(16.)).child(t("account.usage.lots.other")).into_any_element(),
                        div().truncate().pr(px(16.)).child(t("account.usage.lots.allModels")).into_any_element(),
                        div().truncate().pr(px(16.)).tabular().child(group(amount)).into_any_element(),
                        div().text_color(p.tertiary).child("—").into_any_element(),
                        div().truncate().child(never.clone()).into_any_element(),
                    ],
                    p,
                ),
                Row::Lot(index, lot) => {
                    let source = if lot.source == "purchase" && lot.bonus {
                        t("account.usage.lots.purchaseBonus")
                    } else {
                        t(&format!("account.usage.kinds.{}", if lot.source.is_empty() { "adjust" } else { &lot.source }))
                    };
                    let scope = if lot.restricted {
                        self.free_scope(index, lot, lots, models, p, cx).into_any_element()
                    } else {
                        div().truncate().child(t("account.usage.lots.allModels")).into_any_element()
                    };

                    table_row(
                        &cols,
                        vec![
                            div()
                                .h_flex()
                                .items_center()
                                .gap(px(8.))
                                .pr(px(16.))
                                .child(div().truncate().child(source))
                                .children(lot.frozen.then(|| status_pill(t("account.usage.lots.frozen"), p)))
                                .into_any_element(),
                            div().w_full().pr(px(16.)).child(scope).into_any_element(),
                            div()
                                .truncate()
                                .pr(px(16.))
                                .tabular()
                                .child(format!("{} / {}", group(lot.credits), group(lot.granted)))
                                .into_any_element(),
                            div().truncate().tabular().child(format_date(&lot.created_at)).into_any_element(),
                            div()
                                .truncate()
                                .tabular()
                                .child(lot.expires_at.as_deref().map_or_else(|| never.clone(), format_date))
                                .into_any_element(),
                        ],
                        p,
                    )
                }
            });
        }

        if total == 0 {
            table = table.child(table_empty(t("account.usage.lots.empty"), p));
        }

        div()
            .mt(px(16.))
            .pt(px(16.))
            .border_t_1()
            .border_color(p.alpha2)
            .child(section_title(t("account.usage.lots.title"), false, p))
            .child(table)
            .when(total > 0, |block| {
                block.child(
                    div()
                        .mt(px(16.))
                        .h_flex()
                        .items_start()
                        .justify_between()
                        .gap(px(16.))
                        .child(div().t_caption().text_color(p.tertiary).child(t("account.usage.lots.order")))
                        .when(total > LOT_ROWS && !self.expanded, |row| {
                            row.child(
                                div()
                                    .id("lots-expand")
                                    .flex_none()
                                    .h_flex()
                                    .items_center()
                                    .t_caption()
                                    .text_color(p.secondary)
                                    .cursor_pointer()
                                    .hover(|item| item.text_color(p.primary))
                                    .child(t_with("account.usage.lots.showAll", &[("count", total.to_string())]))
                                    .child(icon("chevron-down", 16, p.tertiary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.expanded = true;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
    }

    /// 免费积分的适用范围：分类的展示名称，没有时为勾选的可用模型；点击打开适用模型的弹层
    fn free_scope(
        &self,
        index: usize,
        lot: &CreditLot,
        lots: &CreditLots,
        models: &[shotpoet_core::api::models::Model],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scoped: Vec<&shotpoet_core::api::models::Model> = if lot.category.is_empty() {
            Vec::new()
        } else {
            models.iter().filter(|model| model.free_categories.contains(&lot.category)).collect()
        };
        if scoped.is_empty() {
            return div().truncate().child(t("account.usage.lots.noModels")).into_any_element();
        }

        let names: Vec<String> = scoped.iter().map(|model| model.name.clone()).collect();
        let label = lots.categories.get(&lot.category);
        let title = label.and_then(|label| {
            label
                .translations
                .get(i18n::language().code())
                .filter(|text| !text.is_empty())
                .cloned()
                .or_else(|| (!label.title.is_empty()).then(|| label.title.clone()))
        });
        let summary = title.unwrap_or_else(|| match names.len() {
            1 => names[0].clone(),
            2 => t_with("pricing.packs.twoModels", &[("first", names[0].clone()), ("second", names[1].clone())]),
            count => t_with("pricing.packs.moreModels", &[("model", names[0].clone()), ("count", (count - 1).to_string())]),
        });
        let open = self.open == Some(Open::Scope(index));
        let cell = self.scope_cells.get(&index.to_string());

        div()
            .flex()
            .min_w_0()
            .child(filter_trigger(("scope", index), summary, open, &cell, p).text_color(p.primary).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.menu = None;
                    this.open = if this.open == Some(Open::Scope(index)) { None } else { Some(Open::Scope(index)) };
                    cx.notify();
                },
            )))
            .into_any_element()
    }
}

/// 适用模型的弹层：宽 288、最高 320，按图片与视频分组，分类限定了档位时列出可用档位
fn scope_card(lot: &CreditLot, models: &[shotpoet_core::api::models::Model], p: Palette) -> impl IntoElement {
    use shotpoet_core::api::models::Kind;

    let scoped: Vec<&shotpoet_core::api::models::Model> =
        models.iter().filter(|model| model.free_categories.contains(&lot.category)).collect();
    let groups = [(Kind::Image, "common.image"), (Kind::Video, "common.video")];
    let mut card = div()
        .id("scope-card")
        .w(px(288.))
        .max_h(px(320.))
        .p(px(8.))
        .rounded(px(20.))
        .bg(p.surface)
        .shadow(p.popover())
        .overflow_y_scroll()
        .text_color(p.primary);
    let mut first = true;

    for (kind, key) in groups {
        let items: Vec<_> = scoped.iter().filter(|model| model.kind == kind).collect();
        if items.is_empty() {
            continue;
        }

        if !first {
            card = card.child(crate::ui::menu::separator(p));
        }
        first = false;
        card = card.child(div().p(px(8.)).t_caption().text_color(p.tertiary).child(t(key)));

        for model in items {
            let tiers =
                model.free_tiers.get(&lot.category).map(|tiers| tiers.iter().map(|tier| tier_label(tier)).collect::<Vec<_>>().join(", "));

            card = card.child(div().p(px(8.)).child(div().t_body().child(model.name.clone())).children(tiers.map(|tiers| {
                div().mt(px(2.)).t_caption().text_color(p.tertiary).child(t_with("account.usage.lots.tiers", &[("tiers", tiers)]))
            })));
        }
    }

    card
}

/// 积分单价的键的显示名称，如 `2K` 或 `2K · High`
fn tier_label(key: &str) -> String {
    match key.split_once(':') {
        Some((resolution, quality)) => {
            let mut chars = quality.chars();
            let quality = chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default();

            format!("{resolution} · {quality}")
        }
        None => key.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn csv_cells_quote_and_neutralise_formulas() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(csv_cell("-5"), "'-5");
    }

    #[::core::prelude::v1::test]
    fn log_detail_prefers_the_title_then_fixed_descriptions() {
        assert_eq!(log_detail("charge", "Night scene", false), "Night scene");
        assert_eq!(log_detail("daily", "", false), t("account.usage.details.daily"));
        assert_eq!(log_detail("charge", "", true), t("account.usage.details.transcription"));
        assert_eq!(log_detail("refund", "", true), t("account.usage.details.transcriptionRefund"));
        assert_eq!(log_detail("unknown", "", false), "");
    }

    #[::core::prelude::v1::test]
    fn periods_cover_whole_days_and_months() {
        assert!(Period::All.range().is_none());

        for period in [Period::Days7, Period::Days30, Period::Days90, Period::ThisMonth, Period::LastMonth] {
            let (from, to) = period.range().unwrap();
            assert!(from < to, "{from} < {to}");
        }

        let (from, to) = Period::ThisMonth.range().unwrap();
        let local = |value: &str| chrono::DateTime::parse_from_rfc3339(value).unwrap().with_timezone(&Local);
        assert_eq!(local(&from).day(), 1);
        assert_eq!(local(&to).day(), 1);
    }

    #[::core::prelude::v1::test]
    fn tier_labels_name_the_quality() {
        assert_eq!(tier_label("2K"), "2K");
        assert_eq!(tier_label("2K:high"), "2K · High");
    }
}
