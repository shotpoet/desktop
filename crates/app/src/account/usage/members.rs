//! 团队工作区的积分流水成员筛选

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::billing::LogMember;

use super::{Open, UsagePanel};
use crate::i18n::t;
use crate::ui::{
    menu::{Entry, Item, MenuView},
    tooltip,
};

pub(super) fn cell(index: usize, member: Option<&LogMember>) -> AnyElement {
    let name = member.map(|member| member.name.as_str()).filter(|name| !name.is_empty()).unwrap_or("—");
    let email = member.map(|member| member.email.clone()).filter(|email| !email.is_empty());
    div()
        .id(("credit-member", index))
        .truncate()
        .pr(px(16.))
        .child(name.to_string())
        .when_some(email, |row, email| row.tooltip(tooltip::text(email)))
        .into_any_element()
}

fn notice(key: &str) -> Entry {
    let mut item = Item::new(t(key), |_, _| {});
    item.disabled = true;
    Entry::Item(item)
}

impl UsagePanel {
    pub(super) fn open_member_menu(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if self.open == Some(Open::Member) || store.account.workspace.is_none() || !store.can_manage_billing() {
            return self.close(cx);
        }

        let me = cx.entity().downgrade();
        let current = self.member.as_ref().map(|(key, _)| key.clone());
        let entry = move |member: Option<(String, String)>, label: String| {
            let me = me.clone();
            let checked = current.as_ref() == member.as_ref().map(|(key, _)| key);
            Entry::Item(
                Item::new(label, move |_, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.member.clone_from(&member);
                        this.set_page(1, cx);
                    });
                })
                .checked(checked),
            )
        };

        let all = entry(None, t("account.usage.allMembers"));
        let width = 300.;
        self.open_menu(Open::Member, vec![all.clone(), notice("account.team.loading")], width, cx);
        let Some((view, _)) = &self.menu else { return };
        let menu = view.downgrade();
        self.store.update(cx, |store, cx| {
            store.load_log_members(
                move |result, cx| {
                    let _ = menu.update(cx, |view, cx| {
                        let mut entries = vec![all];
                        match result {
                            Ok(members) => {
                                for member in members.into_iter().filter(|member| !member.key.is_empty()) {
                                    let name = if member.name.is_empty() { member.email.clone() } else { member.name };
                                    let label = if member.email.is_empty() || member.email == name {
                                        name.clone()
                                    } else {
                                        format!("{name} · {}", member.email)
                                    };
                                    entries.push(entry(Some((member.key, name)), label));
                                }
                            }
                            Err(_) => entries.push(notice("account.loadFailed")),
                        }
                        *view = MenuView::new(entries, width).max_height(320.);
                        cx.notify();
                    });
                },
                cx,
            );
        });
    }
}
