//! 画布账户、用量和缩放档位

use super::*;
use crate::account::OpenCanvasAccount;
use crate::ui::avatar::{Tone, avatar};
use crate::ui::number::integer;
use crate::ui::popup::{Align, BoundsCell, Place, Side, popup};
use shotpoet_core::api::canvas::BoardCredits;

#[derive(Default)]
pub(super) struct Controls {
    pub(super) zoom: BoundsCell,
    credits: BoundsCell,
    account: BoundsCell,
    menu: Option<Menu>,
}

enum Menu {
    Zoom,
    Credits { board: String, summary: Option<Result<BoardCredits, ()>>, _load: Task<()> },
}

impl Canvas {
    pub(super) fn zoom_menu(&mut self, cx: &mut Context<Self>) {
        self.controls.menu = Some(Menu::Zoom);
        cx.notify();
    }

    fn open_credits(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.board.is_empty() {
            return;
        }
        let board = self.board.clone();
        let client = self.store.read(cx).client.clone();
        self.store.update(cx, AppStore::load_profile);
        let load = cx.spawn(async move |this, cx| {
            let key = board.clone();
            let result = shotpoet_core::spawn(async move { client.canvas_credits(&key).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.owner()
                    && this.board == board
                    && let Some(Menu::Credits { board: current, summary, .. }) = &mut this.controls.menu
                    && *current == board
                {
                    *summary = Some(match result {
                        Ok(Ok(usage)) => Ok(usage),
                        _ => Err(()),
                    });
                    cx.notify();
                }
            });
        });
        self.controls.menu = Some(Menu::Credits { board: self.board.clone(), summary: None, _load: load });
        cx.notify();
    }

    pub(super) fn canvas_account(&self, window: &mut Window, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.owner() || self.visible_size().0 < 768. {
            return None;
        }
        let p = cx.theme();
        let store = self.store.read(cx);
        let name = ui::account_name(&store.account.name, &store.account.email);
        let balance = ui::motion::tween_int(window, "canvas-credits", store.spendable_credits());
        let active = matches!(self.controls.menu, Some(Menu::Credits { .. }));
        let top = if self.tools.pinned("top") { 68. } else { 16. };
        let trigger = |id| {
            div()
                .id(id)
                .relative()
                .h_flex()
                .flex_none()
                .items_center()
                .h(px(32.))
                .gap(px(4.))
                .rounded(px(10.))
                .cursor_pointer()
                .hover(|s| s.bg(p.alpha1))
        };
        Some(
            div()
                .absolute()
                .top(px(top))
                .right(px(self.inspector_width() + self.hud_right()))
                .h_flex()
                .items_center()
                .occlude()
                .rounded(px(12.))
                .p(px(2.))
                .bg(p.surface)
                .shadow(p.tile())
                .child(
                    trigger("canvas-credits")
                        .px(px(8.))
                        .when(active, |d| d.bg(p.alpha1))
                        .t_caption_strong()
                        .tabular()
                        .text_color(p.secondary)
                        .child(self.controls.credits.track())
                        .child(icon("credit-solid", 16, p.accent))
                        .child(integer(balance))
                        .tooltip(ui::tooltip::text(t("common.credits")))
                        .on_click(cx.listener(|this, _, _, cx| this.open_credits(cx))),
                )
                .child(
                    trigger("canvas-account")
                        .pl(px(2.))
                        .pr(px(5.))
                        .child(self.controls.account.track())
                        .child(avatar(28., &name, store.acct.avatar.clone(), Tone::Secondary, p))
                        .child(icon("chevron-down", 16, p.tertiary))
                        .tooltip(ui::tooltip::text(t("nav.manageAccount")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let anchor = this.controls.account.clone();
                            this.store.update(cx, |_, cx| cx.emit(OpenCanvasAccount(anchor)));
                        })),
                )
                .into_any_element(),
        )
    }

    fn dismiss_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controls.menu = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn control_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        let (anchor, side, content) = match self.controls.menu.as_ref()? {
            Menu::Zoom => {
                let mut menu = div().v_flex().p(px(6.)).w(px(138.)).rounded(px(14.)).bg(p.surface).shadow(p.tile());
                for level in [200, 100, 50, 25] {
                    let selected = (self.scale * 100.).round() as i32 == level;
                    menu = menu.child(
                        div()
                            .id(("zoom-percent", level as usize))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .justify_between()
                            .cursor_pointer()
                            .h(px(36.))
                            .px(px(9.))
                            .rounded(px(9.))
                            .t_body()
                            .tabular()
                            .hover(|d| d.bg(p.surface_hover))
                            .child(format!("{level}%"))
                            .when(selected, |d| d.child(icon("check", 16, p.accent)))
                            .when(!selected && level == 100, |d| {
                                d.child(div().t_caption().text_color(p.tertiary).child(if cfg!(target_os = "macos") {
                                    "⌘1"
                                } else {
                                    "Ctrl+1"
                                }))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.zoom(this.center(), level as f32 / 100., cx);
                                this.dismiss_control(window, cx);
                            })),
                    );
                }
                (self.controls.zoom.get(), Side::Above, menu)
            }
            Menu::Credits { board, summary, .. } => {
                if !self.owner() || self.board != *board || self.visible_size().0 < 768. {
                    self.controls.menu = None;
                    return None;
                }
                let store = self.store.read(cx);
                let row = |key: &str, value: String, strong: bool| {
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .h(px(32.))
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(p.alpha1)
                        .child(div().t_caption().text_color(p.tertiary).child(t(key)))
                        .child(div().min_w_0().truncate().t_caption().tabular().when(strong, |d| d.t_body_strong()).child(value))
                };
                let mut body = div()
                    .v_flex()
                    .p(px(16.))
                    .w(px(300.))
                    .rounded(px(16.))
                    .bg(p.surface)
                    .shadow(p.tile())
                    .child(div().mb(px(8.)).t_body_strong().child(t("common.credits")))
                    .child(row("canvas.credits.available", integer(store.spendable_credits()), true));
                match summary {
                    None => body = body.child(row("canvas.credits.spent", "…".into(), true)),
                    Some(Err(())) => {
                        body = body.child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("canvas.credits.loadFailed")))
                    }
                    Some(Ok(total)) => {
                        body = body.child(row("canvas.credits.spent", integer(total.spent), true));
                        for (key, part) in [
                            ("canvas.credits.images", &total.images),
                            ("canvas.credits.videos", &total.videos),
                            ("canvas.credits.audios", &total.audios),
                            ("canvas.credits.speech", &total.speech),
                        ] {
                            if part.count > 0 {
                                let value = t_with(
                                    "canvas.credits.times",
                                    &[("count", part.count.to_string()), ("credits", integer(part.credits))],
                                );
                                body = body.child(row(key, value, false));
                            }
                        }
                    }
                }
                if store.can_manage_billing() {
                    body = body.child(div().mt(px(12.)).child(button::primary("canvas-buy", t("nav.buyCredit")).on_click(cx.listener(
                        |this, _, window, cx| {
                            let store = this.store.read(cx);
                            if store.can_manage_billing()
                                && let Ok(url) = store.client.site().join("/pricing")
                            {
                                cx.open_url(url.as_str());
                            }
                            this.dismiss_control(window, cx);
                        },
                    ))));
                }
                (self.controls.credits.get(), Side::Below, body)
            }
        };
        let target = cx.weak_entity();
        Some(popup(window, cx, anchor, Place::new(side, Align::End, 8.).menu(), content, move |window, cx| {
            let _ = target.update(cx, |this, cx| this.dismiss_control(window, cx));
        }))
    }
}
