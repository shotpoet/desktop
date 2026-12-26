//! 个人与团队资源库，支持本地目录、已挂载的网络共享和系统文件管理器中的 SMB 连接

use std::path::PathBuf;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::parts::*;
use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::{button, dialog, field};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod smb;

pub struct FolderPanel {
    store: Entity<AppStore>,
    address: Entity<InputState>,
    connecting: bool,
    resolving: Option<Task<()>>,
}

impl FolderPanel {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let sample = if cfg!(windows) { r"\\nas\Media" } else { "smb://nas.local/Media" };
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(sample));
        cx.subscribe_in(&address, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.connect(cx),
            InputEvent::Change => {
                this.resolving = None;
                this.connecting = false;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        Self { store, address, connecting: false, resolving: None }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let value = self.address.read(cx).value();
        let input = value.trim();
        if input.is_empty() || self.store.read(cx).acct.choosing || self.resolving.is_some() {
            return;
        }
        let path = PathBuf::from(input);
        if path.is_absolute() {
            self.store.update(cx, |store, cx| store.use_root(path, cx));
            return;
        }

        if let Ok(url) = url::Url::parse(input)
            && url.scheme() == "smb"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
        {
            #[cfg(windows)]
            {
                if let Some(path) = url::Url::parse(&format!("file://{}{}", url.host_str().unwrap(), url.path()))
                    .ok()
                    .and_then(|url| url.to_file_path().ok())
                {
                    self.store.update(cx, |store, cx| store.use_root(path, cx));
                    return;
                }
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Some(share) = smb::Share::parse(input) {
                self.resolve_share(share, url, cx);
                return;
            }
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            {
                cx.open_url(url.as_str());
                self.connecting = true;
                self.store.update(cx, |store, cx| {
                    store.acct.folder_error = None;
                    cx.notify();
                });
                return;
            }
        }
        self.store.update(cx, |store, cx| {
            store.acct.folder_error = Some(t("account.folder.addressError"));
            cx.notify();
        });
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn resolve_share(&mut self, share: smb::Share, url: url::Url, cx: &mut Context<Self>) {
        let Some(workspace) = self.store.read(cx).local.as_ref().map(|local| local.workspace.clone()) else { return };
        self.connecting = false;
        self.store.update(cx, |store, cx| {
            store.acct.folder_error = None;
            cx.notify();
        });
        self.resolving = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { share.directory() }).await;
            let _ = this.update(cx, |this, cx| {
                this.resolving = None;
                cx.notify();
                let store = this.store.read(cx);
                if store.acct.choosing || store.local.as_ref().is_none_or(|local| !std::sync::Arc::ptr_eq(&local.workspace, &workspace)) {
                    return;
                }
                match result {
                    Ok(Some(path)) => this.store.update(cx, |store, cx| store.use_root(path, cx)),
                    Ok(None) => {
                        cx.open_url(url.as_str());
                        this.connecting = true;
                    }
                    Err(()) => this.store.update(cx, |store, cx| {
                        store.acct.folder_error = Some(t("account.folder.invalid"));
                        cx.notify();
                    }),
                }
            });
        }));
        cx.notify();
    }
}

impl Render for FolderPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let state = self.store.read(cx);
        let root = state.root.clone();
        let busy = state.acct.folder_busy;
        let disabled = state.local.is_none() || state.acct.choosing || self.resolving.is_some();
        let error = state.acct.folder_error.clone();
        let others: Vec<_> = state.acct.recent_roots.iter().filter(|path| Some(*path) != root.as_ref()).cloned().collect();
        let team = state.account.workspace.as_ref();
        let scope = team.map_or_else(|| t("team.personal"), |team| team.name.clone());
        let (status, warning) = state.library_status();
        let store = self.store.clone();
        let retry = self.store.clone();

        let actions = div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .children(root.clone().map(|path| {
                button::outline("reveal-root", t("agent.local.reveal"))
                    .disabled(state.sync.offline)
                    .on_click(move |_, _, cx| cx.reveal_path(&path))
            }))
            .child(
                button::primary("choose-root", t(if root.is_some() { "account.folder.change" } else { "account.folder.choose" }))
                    .disabled(disabled)
                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.choose_root(cx))),
            )
            .into_any_element();

        let sync = root.as_ref().map(|_| {
            setting(
                t("account.folder.sync"),
                status,
                warning,
                Some(
                    button::outline("sync-library", t("account.folder.retry"))
                        .small()
                        .disabled(disabled || state.sync.pending > 0)
                        .on_click(move |_, _, cx| retry.update(cx, |store, cx| store.sync_library(cx)))
                        .into_any_element(),
                ),
                p,
            )
        });

        let connect = button::outline("use-address", t("account.folder.connect"))
            .busy(self.resolving.is_some())
            .disabled(disabled || self.address.read(cx).value().trim().is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.connect(cx)));

        panel("folder-panel")
            .child(section_title(t("account.folder.title"), true, p))
            .child(
                div()
                    .mt(px(20.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().t_body_strong().child(t("account.folder.location")))
                    .child(status_pill(scope, p)),
            )
            .child(
                div()
                    .mt(px(12.))
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .t_caption()
                            .text_color(p.secondary)
                            .child(root.as_ref().map_or_else(|| t("account.folder.empty"), |root| root.display().to_string())),
                    )
                    .child(actions),
            )
            .when(busy, |panel| panel.child(div().mt(px(8.)).t_caption().text_color(p.warning).child(t("account.folder.busy"))))
            .children(sync)
            .when(!state.sync.failures.is_empty(), |view| {
                view.child(div().mt(px(6.)).t_caption().text_color(p.warning).child(state.sync.failures.join(" · ")))
            })
            .when(root.is_some() && !state.sync.history, |view| {
                let target = self.store.clone();
                let expected = root.clone();
                let history = button::outline("sync-history", t("account.folder.backfill"))
                    .small()
                    .disabled(disabled || state.sync.offline || state.sync.scanning || state.sync.pending != 0)
                    .on_click(move |_, _, cx| {
                        let target = target.clone();
                        let expected = expected.clone();
                        dialog::confirm(
                            cx,
                            dialog::Confirm {
                                title: t("account.folder.history").into(),
                                text: t("account.folder.historyHint").into(),
                                ok: t("account.folder.backfill").into(),
                                danger: false,
                                on_ok: std::rc::Rc::new(move |_, cx| {
                                    target.update(cx, |store, cx| {
                                        if expected == store.root {
                                            store.sync_history(cx);
                                        }
                                    })
                                }),
                            },
                        );
                    });
                view.child(setting(
                    t("account.folder.history"),
                    t("account.folder.historyHint"),
                    false,
                    Some(history.into_any_element()),
                    p,
                ))
            })
            .when(root.is_some() && state.sync.history, |view| {
                view.child(div().mt(px(8.)).t_caption().text_color(p.secondary).child(t("account.folder.included")))
            })
            .child(div().mt(px(24.)).t_body_strong().child(t("account.folder.network")))
            .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.folder.mounted")))
            .child(
                div()
                    .mt(px(12.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(field::input(&self.address, window, cx)))
                    .child(connect),
            )
            .when(self.connecting, |panel| {
                panel.child(div().mt(px(8.)).t_caption().text_color(p.secondary).child(t("account.folder.pickMounted")))
            })
            .children(error.map(|error| div().mt(px(8.)).t_caption().text_color(p.warning).child(error)))
            .when(!others.is_empty(), |panel| {
                panel.child(div().mt(px(20.)).v_flex().gap(px(8.)).child(div().t_body_strong().child(t("account.folder.recent"))).children(
                    others.into_iter().enumerate().map(|(index, path)| {
                        let store = self.store.clone();
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(16.))
                            .child(
                                div().flex_1().min_w_0().truncate().t_caption().text_color(p.secondary).child(path.display().to_string()),
                            )
                            .child(
                                button::outline(("recent-root", index), t("account.folder.choose"))
                                    .small()
                                    .disabled(disabled)
                                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.use_root(path.clone(), cx))),
                            )
                    }),
                ))
            })
            .child(
                div()
                    .mt(px(24.))
                    .pt(px(16.))
                    .border_t_1()
                    .border_color(p.alpha2)
                    .v_flex()
                    .gap(px(8.))
                    .t_caption()
                    .text_color(p.tertiary)
                    .child(t("account.folder.saving"))
                    .child(t(if team.is_some() { "account.folder.team" } else { "account.folder.local" })),
            )
    }
}
