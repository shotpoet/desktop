//! Billing：按时间倒序分页列出已付款与已退款的订单，每笔都可以下载发票

use gpui_kit::*;

use super::parts::*;
use crate::i18n::t;
use crate::store::{AppStore, Load};
use crate::theme::{ThemeExt, Typography};

pub struct BillingPanel {
    store: Entity<AppStore>,
    page: u32,
}

impl BillingPanel {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store, page: 1 }
    }

    pub fn reset(&mut self) {
        self.page = 1;
    }

    fn set_page(&mut self, page: u32, cx: &mut Context<Self>) {
        self.page = page;
        self.store.update(cx, |store, cx| store.load_orders(page, cx));
    }
}

impl Render for BillingPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let orders = self.store.read(cx).acct.orders.clone();
        let cols = [Col::Fr(154.), Col::Fr(114.), Col::Fr(103.), Col::Fr(85.), Col::Fr(120.)];
        let header = table_header(
            &cols,
            header_labels(&["common.date", "common.type", "account.billing.amount", "common.status", "account.billing.invoice"]),
            true,
            p,
        );
        let mut table = div().mt(px(16.)).child(header);
        let mut pager = None;

        match &orders {
            Load::Ready(page) => {
                for (index, order) in page.items.iter().enumerate() {
                    let kind = if order.gift {
                        "gift"
                    } else if order.kind == "custom" {
                        "custom"
                    } else {
                        "pack"
                    };
                    let invoice = if order.payment_id.is_empty() {
                        div().child("—").into_any_element()
                    } else {
                        let payment = order.payment_id.clone();
                        let store = self.store.clone();

                        div()
                            .id(("invoice", index))
                            .cursor_pointer()
                            .hover(|link| link.text_decoration_1())
                            .child(t("common.download"))
                            .on_click(move |_, _, cx| {
                                let name = format!("invoice-{payment}");
                                store.update(cx, |store, cx| {
                                    store.invoice(
                                        payment.clone(),
                                        move |result, cx| match result {
                                            Ok(bytes) => {
                                                let extension = if bytes.starts_with(b"%PDF") { "pdf" } else { "html" };
                                                save_file(cx, &format!("{name}.{extension}"), bytes);
                                            }
                                            Err(message) => crate::ui::toast::error(cx, message),
                                        },
                                        cx,
                                    )
                                });
                            })
                            .into_any_element()
                    };

                    table = table.child(table_row(
                        &cols,
                        vec![
                            div()
                                .tabular()
                                .child(format_datetime(order.paid_at.as_deref().unwrap_or(&order.created_at)))
                                .into_any_element(),
                            div().truncate().child(t(&format!("account.billing.types.{kind}"))).into_any_element(),
                            div()
                                .tabular()
                                .child(format!("{} USD", crate::ui::number::decimal(order.price as f64 / 100., 2)))
                                .into_any_element(),
                            status_pill(
                                t(&format!("account.billing.status.{}", if order.status == "paid" { "paid" } else { "refunded" })),
                                p,
                            )
                            .into_any_element(),
                            invoice,
                        ],
                        p,
                    ));
                }

                if page.items.is_empty() {
                    table = table.child(table_empty(t("account.billing.empty"), p));
                }

                let me = cx.entity().downgrade();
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
            Load::Failed(_) => table = table.child(table_empty(t("account.loadFailed"), p)),
            _ => {}
        }

        panel("billing-panel").child(section_title(t("account.tabs.billing"), false, p)).child(table).children(pager)
    }
}
