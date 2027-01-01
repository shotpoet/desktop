//! 画布的用量、缩放与顶栏菜单

use super::*;
use crate::ui::menu::MenuView;
use crate::ui::number::integer;
use crate::ui::popup::{Align, BoundsCell, CellMap, Place, Side, popup};
use shotpoet_core::api::canvas::BoardCredits;

#[derive(Default)]
pub(super) struct Controls {
    pub(super) zoom: BoundsCell,
    pub(super) credits: BoundsCell,
    pub(super) account: BoundsCell,
    pub(super) help: BoundsCell,
    pub(super) pointer: BoundsCell,
    pub(super) boards: BoundsCell,
    pub(super) tabs: CellMap,
    /// 正在新建画布
    pub(super) creating: bool,
    pub(super) menu: Option<Menu>,
}

pub(super) enum Menu {
    Zoom { input: Entity<InputState>, _submit: Subscription },
    List { view: Entity<MenuView>, anchor: BoundsCell, place: Place, _closed: Subscription },
    Credits { board: String, summary: Option<Result<BoardCredits, ()>>, _load: Task<()> },
}

impl Canvas {
    pub(super) fn zoom_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| InputState::new(window, cx).validate(|text, _| text.len() <= 3 && text.chars().all(|c| c.is_ascii_digit())));
        let submit = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Ok(level) = input.read(cx).value().trim().parse::<f32>()
            {
                this.zoom(this.center(), (level / 100.).max(0.01), cx);
                this.dismiss_control(window, cx);
            }
        });
        self.controls.menu = Some(Menu::Zoom { input, _submit: submit });
        self.sync_zoom(window, cx);
    }

    /// 比例改变后更新输入框
    pub(super) fn sync_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Menu::Zoom { input, .. }) = &self.controls.menu {
            let level = format!("{:.0}", self.scale * 100.);
            input.update(cx, |input, cx| input.set_value(level, window, cx));
        }
        cx.notify();
    }

    pub(super) fn open_credits(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn dismiss_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controls.menu = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn control_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        if let Some(Menu::List { view, anchor, place, .. }) = &self.controls.menu {
            let (view, anchor, place) = (view.clone(), anchor.get(), *place);
            let target = cx.weak_entity();
            return Some(popup(window, cx, anchor, place, view, move |window, cx| {
                let _ = target.update(cx, |this, cx| this.dismiss_control(window, cx));
            }));
        }
        if let Some(Menu::Zoom { input, .. }) = &self.controls.menu {
            let content = self.zoom_view(&input.clone(), window, cx);
            let target = cx.weak_entity();
            let place = Place::new(Side::Above, Align::Start, 8.).menu();
            return Some(popup(window, cx, self.controls.zoom.get(), place, content, move |window, cx| {
                let _ = target.update(cx, |this, cx| this.dismiss_control(window, cx));
            }));
        }
        let (anchor, side, content) = match self.controls.menu.as_ref()? {
            Menu::List { .. } | Menu::Zoom { .. } => return None,
            Menu::Credits { board, summary, .. } => {
                if !self.owner() || self.board != *board {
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
                    .rounded(px(20.))
                    .bg(p.surface)
                    .shadow(p.popover())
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
