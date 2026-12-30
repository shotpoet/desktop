//! 账户：侧栏底部的账户入口与账户菜单、账户管理弹窗各分页、项目积分抽屉与更新提示

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::account::Team;

use crate::canvas::Canvas;
use crate::i18n::{self, Language, t};
use crate::store::AppStore;
use crate::theme::{self, Palette, Preference, ThemeExt, Typography};
use crate::ui::avatar::{Tone, avatar};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView};
use crate::ui::popup::{Align, BoundsCell, Place, Side, popup};
use crate::ui::{account_name, compact_credits, icon};

mod billing;
mod channels;
mod dialog;
mod drawer;
mod editors;
mod folder;
mod mcp;
mod ownmodels;
mod parts;
mod profile;
mod referral;
mod team;
mod usage;

pub use dialog::Tab;
use dialog::{AccountDialog, DialogEvent};
pub(crate) use parts::save_file;

enum Request {
    Dialog(Tab),
}

pub(crate) struct SwitchWorkspace(pub String);

pub(crate) struct OpenCanvasAccount(pub BoundsCell);
impl EventEmitter<OpenCanvasAccount> for AppStore {}

fn leave_for_account(canvas: Option<&WeakEntity<Canvas>>, next: Rc<dyn Fn(&mut App)>, cx: &mut App) {
    if let Some(canvas) = canvas {
        let _ = canvas.update(cx, |this, cx| this.leave_for_account(next, cx));
    } else {
        next(cx);
    }
}

impl EventEmitter<SwitchWorkspace> for AppStore {}

pub(crate) struct SwitchAccount {
    panel: WeakEntity<team::TeamPanel>,
    pub(crate) confirmed: bool,
    _hold: Rc<()>,
}
impl EventEmitter<SwitchAccount> for AppStore {}

pub(crate) struct LeaveTeam(Rc<dyn Fn(&mut App)>);
impl EventEmitter<LeaveTeam> for AppStore {}

pub(crate) struct RemoveDevices {
    _hold: Rc<()>,
}
impl EventEmitter<RemoveDevices> for AppStore {}

/// 将未发提醒合并到原操作确认框。取消或失去工作区时随确认框释放队列
pub(crate) fn confirm_agent_exit(store: &Entity<AppStore>, mut request: crate::ui::dialog::Confirm, cx: &mut App) {
    let hold = store.read(cx).agent_exit.clone();
    let warning = t("agentExit.warning");
    request.text = if request.text.is_empty() { warning } else { format!("{}\n\n{warning}", request.text) }.into();
    request.danger = true;
    let accept = request.on_ok;
    request.on_ok = Rc::new(move |window, cx| {
        let _ = &hold;
        accept(window, cx);
    });
    crate::ui::dialog::confirm(cx, request);
}

pub struct Footer {
    store: Entity<AppStore>,
    sign_out: Rc<dyn Fn(&mut App)>,
    teams: Vec<Team>,
    loading_teams: Option<Task<()>>,
    /// 当前页面是项目的工作台：积分入口打开项目的积分抽屉，否则打开账户的用量
    in_project: bool,
    canvas: Option<WeakEntity<Canvas>>,
    account_cell: BoundsCell,
    pill_cell: BoundsCell,
    menu: Option<(Entity<MenuView>, Subscription)>,
    drawer: bool,
    dialog: Option<(Entity<AccountDialog>, Subscription)>,
    request: Option<Request>,
}

impl Footer {
    pub fn new(store: Entity<AppStore>, sign_out: Rc<dyn Fn(&mut App)>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&store, |this, _, open: &OpenCanvasAccount, cx| {
            if this.canvas.is_some() {
                this.account_cell = open.0.clone();
                this.toggle_menu(cx);
            }
        })
        .detach();
        cx.subscribe(&store, |this, _, _: &crate::store::OpenLibrary, cx| this.request(Request::Dialog(Tab::Folder), cx)).detach();
        cx.subscribe(&store, |this, _, _: &crate::store::OpenTeam, cx| this.request(Request::Dialog(Tab::Team), cx)).detach();
        cx.subscribe(&store, |this, _, _: &crate::store::TeamsChanged, cx| this.load_teams(cx)).detach();

        #[cfg(target_os = "macos")]
        crate::platform::menu::attach_account(cx);

        let mut footer = Self {
            store,
            sign_out,
            teams: Vec::new(),
            loading_teams: None,
            in_project: false,
            canvas: None,
            account_cell: BoundsCell::default(),
            pill_cell: BoundsCell::default(),
            menu: None,
            drawer: false,
            dialog: None,
            request: None,
        };
        footer.load_teams(cx);
        footer
    }

    pub fn set_in_project(&mut self, in_project: bool, cx: &mut Context<Self>) {
        if self.in_project != in_project {
            self.in_project = in_project;
            self.drawer = false;
            cx.notify();
        }
    }

    /// 画布使用右上角的账户菜单与共用账户弹窗
    pub fn set_canvas(&mut self, canvas: Option<WeakEntity<Canvas>>, cx: &mut Context<Self>) {
        self.canvas = canvas;
        self.account_cell = BoundsCell::default();
        self.dialog = None;
        self.request = None;
        #[cfg(target_os = "macos")]
        crate::platform::menu::refresh(cx);
        self.menu = None;
        self.drawer = false;
        cx.notify();
    }

    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.store.read(cx).acct.removing_devices {
            return;
        }
        self.request = Some(request);
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn has_sidebar(&self) -> bool {
        self.canvas.is_none()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.request(Request::Dialog(tab), cx);
    }

    pub(crate) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }

    pub(crate) fn leave_team(&mut self, request: &LeaveTeam, cx: &mut Context<Self>) {
        let Some(canvas) = self.canvas.as_ref() else {
            (request.0)(cx);
            return;
        };
        let Some(dialog) = self.dialog.take() else { return };
        cx.notify();

        // 关闭画布会清空账户弹窗。保存完成后恢复原团队页，保留离开失败时的反馈和重试入口
        let pending = std::cell::Cell::new(Some(dialog));
        let footer = cx.weak_entity();
        let next = request.0.clone();
        leave_for_account(
            Some(canvas),
            Rc::new(move |cx| {
                let _ = footer.update(cx, |this, cx| {
                    if this.canvas.is_none()
                        && this.dialog.is_none()
                        && this.request.is_none()
                        && let Some(dialog) = pending.take()
                    {
                        this.dialog = Some(dialog);
                        cx.notify();
                        next(cx);
                    }
                });
            }),
            cx,
        );
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return self.close_menu(cx);
        }

        self.drawer = false;
        self.store.update(cx, |store, cx| store.load_profile(cx));
        if self.loading_teams.is_none() {
            self.load_teams(cx);
        }
        self.show_menu(cx);
    }

    fn show_menu(&mut self, cx: &mut Context<Self>) {
        let entries = self.menu_entries(cx);
        let view = cx.new(|_| MenuView::new(entries, 288.));
        let subscription = cx.subscribe(&view, |this, _, _: &MenuEvent, cx| this.close_menu(cx));

        self.menu = Some((view, subscription));
        cx.notify();
    }

    fn load_teams(&mut self, cx: &mut Context<Self>) {
        let client = self.store.read(cx).client.clone();

        // 成员关系变化时只采用最新的团队列表
        self.loading_teams = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.teams().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.loading_teams = None;
                if let Ok(Ok(teams)) = result
                    && teams != this.teams
                {
                    this.teams = teams;
                    if this.menu.is_some() {
                        this.show_menu(cx);
                    }
                }
            });
        }));
    }

    fn workspace_menu(&self, cx: &App) -> Option<Entry> {
        let current = self.store.read(cx).account.workspace.as_ref();
        if self.teams.is_empty() && current.is_none() {
            return None;
        }

        let item = |key: &str, name: String, icon: &'static str| {
            let checked = current.map_or("", |workspace| workspace.key.as_str()) == key;
            let store = self.store.clone();
            let key = key.to_owned();
            let canvas = self.canvas.clone();

            Entry::Item(
                Item::new(name, move |_, cx| {
                    if !checked {
                        let store = store.clone();
                        let key = key.clone();
                        leave_for_account(
                            canvas.as_ref(),
                            Rc::new(move |cx| store.update(cx, |_, cx| cx.emit(SwitchWorkspace(key.clone())))),
                            cx,
                        );
                    }
                })
                .icon(icon)
                .checked(checked),
            )
        };
        let personal = t("team.personal");
        let mut entries = vec![item("", personal.clone(), "profile")];
        entries.extend(self.teams.iter().map(|team| item(&team.key, team.name.clone(), "group")));

        Some(Entry::Submenu {
            icon: Some("group"),
            label: current.map_or(personal, |workspace| workspace.name.clone()).into(),
            trail: Some(t("team.workspace").into()),
            width: 224.,
            entries,
        })
    }

    /// 积分胶囊：在项目里打开项目的积分抽屉，否则打开账户的用量
    fn open_credits(&mut self, cx: &mut Context<Self>) {
        if !self.in_project {
            return self.request(Request::Dialog(Tab::Usage), cx);
        }

        self.drawer = !self.drawer;
        if self.drawer
            && let Some(project) = self.store.read(cx).project.clone()
        {
            self.store.update(cx, |store, cx| store.load_project_credits(project, cx));
        }
        cx.notify();
    }

    fn menu_entries(&self, cx: &mut Context<Self>) -> Vec<Entry> {
        let me = cx.entity().downgrade();
        let store = self.store.clone();
        let site = self.store.read(cx).client.site().clone();
        let support = self.store.read(cx).acct.support.clone();
        let open_tab = |tab: Tab| {
            let me = me.clone();

            move |_: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |footer, cx| footer.request(Request::Dialog(tab), cx));
            }
        };
        let page = |path: &'static str| {
            let site = site.clone();

            move |_: &mut Window, cx: &mut App| {
                if let Ok(url) = site.join(path) {
                    cx.open_url(url.as_str());
                }
            }
        };

        let header =
            {
                let store = store.clone();

                Entry::Custom(Rc::new(move |_, cx, _| {
                    let p = cx.theme();
                    let store = store.read(cx);
                    let name = account_name(&store.account.name, &store.account.email);

                    div()
                        .h(px(52.))
                        .p(px(8.))
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(avatar(36., &name, store.acct.avatar.clone(), Tone::Secondary, p))
                        .child(div().min_w_0().child(div().truncate().t_body_strong().child(name)).child(
                            div().truncate().t_caption().text_color(p.disabled).child(
                                store.account.workspace.as_ref().map_or_else(|| store.account.email.clone(), |team| team.name.clone()),
                            ),
                        ))
                        .into_any_element()
                }))
            };

        let credit = {
            let store = store.clone();
            let usage = open_tab(Tab::Usage);
            let buy = page("/pricing");

            Entry::Custom(Rc::new(move |window, cx, dismiss| {
                let p = cx.theme();
                let credits = i18n_number(crate::ui::motion::tween_int(window, "menu-credits", store.read(cx).spendable_credits()));
                let buyer = store.clone();
                let (usage, buy, close_usage, close_buy) = (usage.clone(), buy.clone(), dismiss.clone(), dismiss);

                div()
                    .mt(px(1.))
                    .v_flex()
                    .gap(px(8.))
                    .p(px(8.))
                    .rounded(px(12.))
                    .bg(p.background)
                    .child(
                        div()
                            .id("menu-credit")
                            .h(px(16.))
                            .h_flex()
                            .items_center()
                            .gap(px(2.))
                            .cursor_pointer()
                            .t_caption_strong()
                            .child(div().flex_1().child(t("nav.credit")))
                            .child(div().mr(px(2.)).t_caption().tabular().text_color(p.secondary).child(credits))
                            .child(icon("chevron-right", 16, p.tertiary))
                            .on_click(move |_, window, cx| {
                                usage(window, cx);
                                close_usage(window, cx);
                            }),
                    )
                    .when(store.read(cx).can_manage_billing(), |column| {
                        column.child(
                            div()
                                .id("menu-buy")
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(12.))
                                .bg(p.primary)
                                .text_color(p.inverse)
                                .t_caption_strong()
                                .cursor_pointer()
                                .hover(|button| button.opacity(0.88))
                                .child(t("nav.buyCredit"))
                                .on_click(move |_, window, cx| {
                                    if buyer.read(cx).can_manage_billing() {
                                        buy(window, cx);
                                    }
                                    close_buy(window, cx);
                                }),
                        )
                    })
                    .into_any_element()
            }))
        };

        let themes = Preference::ALL
            .into_iter()
            .map(|choice| {
                Entry::Item(
                    Item::new(t(&format!("nav.themes.{}", choice.code())), move |_, cx| {
                        let appearance = cx.window_appearance();
                        theme::set_preference(choice, appearance, cx);
                    })
                    .icon(choice.icon())
                    .checked(theme::preference() == choice),
                )
            })
            .collect();

        let languages = Language::ALL
            .into_iter()
            .map(|language| {
                let store = store.clone();

                Entry::Item(
                    Item::new(language.label(), move |_, cx| {
                        i18n::set_language(language);
                        #[cfg(target_os = "macos")]
                        crate::platform::menu::refresh(cx);
                        store.update(cx, |store, cx| store.save_language(language.code(), cx));
                        cx.refresh_windows();
                    })
                    .checked(i18n::language() == language),
                )
            })
            .collect();

        let mut support_entries = vec![Entry::Item(Item::new(t("nav.support.help"), page("/help")).icon("help"))];
        let feedback = support.as_ref().map_or_else(|| "mailto:support@shotpoet.ai".to_owned(), |links| links.feedback.clone());
        if !feedback.is_empty() {
            support_entries.push(Entry::Item(Item::new(t("nav.support.feedback"), move |_, cx| cx.open_url(&feedback)).icon("feedback")));
        }
        support_entries.push(Entry::Separator);
        support_entries.push(Entry::Item(Item::new(t("nav.support.terms"), page("/terms.html")).icon("terms")));
        support_entries.push(Entry::Item(Item::new(t("nav.support.privacy"), page("/privacy.html")).icon("privacy")));

        let canvas = self.canvas.clone();
        let logout = self.sign_out.clone();
        let sign_out = Rc::new(move |cx: &mut App| leave_for_account(canvas.as_ref(), logout.clone(), cx));

        let mut entries = vec![header, credit, Entry::Item(Item::new(t("nav.manageAccount"), open_tab(Tab::Profile)).icon("account"))];
        entries.extend(self.workspace_menu(cx));
        entries.extend([
            Entry::Item(Item::new(t("account.team.membership"), open_tab(Tab::Team)).icon("group")),
            Entry::Item(Item::new(t("nav.folder"), open_tab(Tab::Folder)).icon("download")),
            Entry::Item(Item::new(t("account.tabs.editors"), open_tab(Tab::Editors)).icon("agent-editing")),
        ]);
        if store.read(cx).account.workspace.is_none() {
            entries.push(Entry::Item(Item::new(t("nav.channels"), open_tab(Tab::Channels)).icon("layers")));
        }
        entries.extend([
            Entry::Submenu { icon: Some("theme"), label: t("common.theme").into(), trail: None, width: 196., entries: themes },
            Entry::Submenu { icon: Some("globe"), label: t("common.language").into(), trail: None, width: 196., entries: languages },
            Entry::Submenu {
                icon: Some("support"),
                label: t("nav.support.title").into(),
                trail: None,
                width: 220.,
                entries: support_entries,
            },
            Entry::Separator,
            Entry::Item(
                Item::new(t("nav.logOut"), move |_, cx| {
                    if store.read(cx).agent_sending() {
                        crate::ui::toast::error(cx, t("agentExit.sending"));
                        return;
                    }
                    if !store.read(cx).unsent_agent(cx) {
                        sign_out(cx);
                        return;
                    }
                    let sign_out = sign_out.clone();
                    confirm_agent_exit(
                        &store,
                        crate::ui::dialog::Confirm {
                            title: t("nav.logOut").into(),
                            text: "".into(),
                            ok: t("agentExit.logOut").into(),
                            danger: true,
                            on_ok: Rc::new(move |_, cx| sign_out(cx)),
                        },
                        cx,
                    );
                })
                .icon("logout"),
            ),
        ]);

        entries
    }

    fn open_dialog(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.drawer = false;

        match &self.dialog {
            Some((dialog, _)) => dialog.update(cx, |dialog, cx| dialog.select(tab, cx)),
            None => {
                let store = self.store.clone();
                let dialog = cx.new(|cx| AccountDialog::new(store, tab, self.canvas.is_some(), window, cx));
                let subscription = cx.subscribe(&dialog, |this, _, _: &DialogEvent, cx| this.dismiss_dialog(cx));

                self.dialog = Some((dialog, subscription));
            }
        }

        cx.notify();
    }

    fn update_notice(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release = self.store.read(cx).acct.update.clone()?;

        Some(
            div()
                .px(px(8.))
                .pb(px(8.))
                .child(
                    div()
                        .id("update-notice")
                        .h(px(36.))
                        .w_full()
                        .min_w_0()
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .bg(p.accent.opacity(0.08))
                        .hover(|notice| notice.bg(p.accent.opacity(0.16)))
                        .cursor_pointer()
                        .t_body()
                        .text_color(p.primary)
                        .child(icon("download", 16, p.accent))
                        .child(div().truncate().child(i18n::t_with("desktop.update.download", &[("version", release.version.clone())])))
                        .on_click(move |_, _, cx| cx.open_url(&release.page)),
                )
                .into_any_element(),
        )
    }
}

fn i18n_number(value: i64) -> String {
    parts::group(value)
}

impl Render for Footer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(Request::Dialog(tab)) = self.request.take() {
            self.open_dialog(tab, window, cx);
        }

        let p = cx.theme();
        let (name, credits, image, team) = {
            let store = self.store.read(cx);

            (
                account_name(&store.account.name, &store.account.email),
                store.spendable_credits(),
                store.acct.avatar.clone(),
                store.account.workspace.as_ref().map(|workspace| workspace.name.clone()),
            )
        };
        let menu_open = self.menu.is_some();
        let notice = self.update_notice(p, cx);

        let menu = self.menu.as_ref().map(|(view, _)| {
            let me = cx.entity().downgrade();

            let side = if self.canvas.is_some() { Side::Below } else { Side::Right };
            popup(window, cx, self.account_cell.get(), Place::new(side, Align::End, 8.).menu(), view.clone(), move |_, cx| {
                let _ = me.update(cx, |footer, cx| footer.close_menu(cx));
            })
        });
        let drawer = self.drawer.then(|| {
            let me = cx.entity().downgrade();
            let content = drawer::view(&self.store, p, cx);

            popup(window, cx, self.pill_cell.get(), Place::new(Side::Below, Align::End, 8.), content, move |_, cx| {
                let _ = me.update(cx, |footer, cx| {
                    footer.drawer = false;
                    cx.notify();
                });
            })
        });
        let dialog = self.dialog.as_ref().map(|(dialog, _)| {
            let me = cx.entity().downgrade();

            crate::ui::dialog::modal(window, p, dialog.clone(), move |_, cx| {
                let _ = me.update(cx, Footer::dismiss_dialog);
            })
        });

        if self.canvas.is_some() {
            return div().absolute().children(menu).children(dialog);
        }

        div()
            .v_flex()
            .flex_none()
            .children(notice)
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .p(px(8.))
                    .border_t_1()
                    .border_color(p.alpha1)
                    .child(
                        div()
                            .id("account")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h(px(44.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .when(menu_open, |item| item.bg(p.alpha1))
                            .hover(|item| item.bg(p.alpha1))
                            .child(self.account_cell.track())
                            .child(avatar(28., &name, image, Tone::Tertiary, p))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .v_flex()
                                    .child(div().truncate().t_body().text_color(p.primary).child(name))
                                    .when_some(team, |column, name| {
                                        column.child(div().truncate().t_caption().text_color(p.secondary).child(name))
                                    }),
                            )
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.toggle_menu(cx))),
                    )
                    .child(
                        div()
                            .id("credits")
                            .relative()
                            .h(px(32.))
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .rounded_full()
                            .t_caption_strong()
                            .tabular()
                            .text_color(p.secondary)
                            .cursor_pointer()
                            .hover(|item| item.bg(p.alpha1))
                            .child(self.pill_cell.track())
                            .child(icon("credit-solid", 16, p.accent))
                            .child(compact_credits(credits))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.open_credits(cx))),
                    ),
            )
            .children(menu)
            .children(drawer)
            .children(dialog)
    }
}
