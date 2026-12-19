//! 本地文件夹：Agent 项目的产物保存到这里，选根目录、在访达中显示与最近用过的根目录

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::parts::*;
use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::button;

pub struct FolderPanel {
    store: Entity<AppStore>,
}

impl FolderPanel {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store }
    }
}

impl Render for FolderPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (root, busy, recent) = {
            let store = self.store.read(cx);

            (store.root.clone(), store.acct.folder_busy, store.acct.recent_roots.clone())
        };
        let store = self.store.clone();
        let reveal = root.clone();

        let actions = div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .children(root.clone().map(|root| {
                button::outline("reveal-root", t("agent.local.reveal"))
                    .on_click(move |_, _, cx| cx.reveal_path(&reveal.clone().unwrap_or(root.clone())))
            }))
            .child(
                button::outline("choose-root", t(if root.is_some() { "account.folder.change" } else { "account.folder.choose" }))
                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.choose_root(cx))),
            )
            .into_any_element();

        let others: Vec<_> = recent.into_iter().filter(|path| Some(path) != root.as_ref()).collect();

        panel("folder-panel")
            .child(section_title(t("account.folder.title"), true, p))
            .child(setting(
                t("account.folder.location"),
                root.as_ref().map_or_else(|| t("account.folder.empty"), |root| root.display().to_string()),
                false,
                Some(actions),
                p,
            ))
            .when(busy, |panel| panel.child(div().mt(px(8.)).t_caption().text_color(p.warning).child(t("account.folder.busy"))))
            .when(!others.is_empty(), |panel| {
                panel.child(div().mt(px(16.)).v_flex().gap(px(8.)).children(others.into_iter().enumerate().map(|(index, path)| {
                    let store = self.store.clone();
                    let target = path.clone();

                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(16.))
                        .child(div().flex_1().min_w_0().truncate().t_caption().text_color(p.secondary).child(path.display().to_string()))
                        .child(
                            button::outline(("recent-root", index), t("account.folder.choose"))
                                .small()
                                .on_click(move |_, _, cx| store.update(cx, |store, cx| store.use_root(target.clone(), cx))),
                        )
                })))
            })
            .child(div().mt(px(24.)).v_flex().gap(px(8.)).t_caption().text_color(p.tertiary).children(
                ["account.folder.saving", "account.folder.reading", "account.folder.local"].map(|key| {
                    div()
                        .h_flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().w(px(12.)).flex_none().child("•"))
                        .child(div().flex_1().min_w_0().child(t(key)))
                }),
            ))
    }
}
