//! 积分抽屉：项目的积分汇总，宽 300、圆角 16 的弹层；读取中显示骨架

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;

use super::parts::group;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, Load};
use crate::theme::{Palette, Typography};

pub fn view(store: &Entity<AppStore>, p: Palette, cx: &App) -> AnyElement {
    let state = store.read(cx).acct.project_credits.clone();
    let count = |key: &str, count: i64, credits: i64| t_with(key, &[("count", count.to_string()), ("credits", group(credits))]);

    let body = match &state {
        Load::Failed(_) => div().mt(px(12.)).t_caption().text_color(p.tertiary).child(t("agent.credits.loadFailed")).into_any_element(),
        Load::Ready(summary) => {
            let mut rows: Vec<(String, String)> = vec![
                (t("agent.credits.available"), group(summary.balance)),
                (t("agent.credits.spent"), group(summary.spent)),
                (t("agent.credits.assetImages"), count("agent.credits.images", summary.asset_images.count, summary.asset_images.credits)),
            ];
            if summary.storyboards.count > 0 {
                rows.push((
                    t("agent.credits.storyboards"),
                    count("agent.credits.images", summary.storyboards.count, summary.storyboards.credits),
                ));
            }
            rows.push((t("agent.credits.videos"), count("agent.credits.segments", summary.videos.count, summary.videos.credits)));
            rows.push((
                t("agent.credits.regenerations"),
                count("agent.credits.times", summary.regenerations.count, summary.regenerations.credits),
            ));
            if summary.local.count > 0 {
                let key = if summary.local.partial { "agent.credits.localCostPartial" } else { "agent.credits.localCost" };
                rows.push((
                    t("agent.credits.local"),
                    t_with(key, &[("count", summary.local.count.to_string()), ("cost", crate::ui::number::usd(summary.local.cost))]),
                ));
            }

            div()
                .mt(px(8.))
                .v_flex()
                .children(rows.into_iter().enumerate().map(|(index, (label, value))| {
                    div()
                        .h(px(32.))
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .t_caption()
                        .when_index(index, p)
                        .child(div().text_color(p.tertiary).child(label))
                        .child(div().truncate().text_color(p.primary).when(index < 2, |value| value.t_body_strong()).child(value))
                }))
                .into_any_element()
        }
        _ => div()
            .mt(px(8.))
            .v_flex()
            .children((0..5).map(|index| {
                div()
                    .h(px(32.))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .when_index(index, p)
                    .child(div().h(px(12.)).w(px(96.)).rounded_full().bg(p.surface_hover))
                    .child(div().h(px(12.)).w(px(56.)).rounded_full().bg(p.surface_hover))
            }))
            .into_any_element(),
    };

    div()
        .w(px(300.))
        .p(px(16.))
        .rounded(px(16.))
        .bg(p.surface)
        .shadow(p.popover())
        .text_color(p.primary)
        .child(div().t_body_strong().child(t("agent.credits.title")))
        .child(body)
        .into_any_element()
}

trait RowLine: Styled + Sized {
    /// 除第一行外，每行顶部有 1px 分割线
    fn when_index(self, index: usize, p: Palette) -> Self {
        if index == 0 { self } else { self.border_t_1().border_color(p.alpha1) }
    }
}

impl<T: Styled + Sized> RowLine for T {}

use gpui_kit::prelude::FluentBuilder as _;
