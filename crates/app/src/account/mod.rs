//! 账户：侧栏底部的账户入口与账户菜单、账户管理弹窗各分页、项目积分抽屉与更新提示

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::account::Team;

use crate::canvas::Canvas;
use crate::i18n::{self, Language, t};
use crate::shell::{rail_icon, rail_row, reveal};
use crate::store::AppStore;
use crate::theme::{self, Palette, Preference, ThemeExt, Typography};
use crate::ui::avatar::{Tone, avatar};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView};
use crate::ui::popup::{Align, BoundsCell, Place, Side, popup};
use crate::ui::wash::Wash as _;
use crate::ui::{account_name, icon, tooltip};
use crate::workspace::layout::{Layout, SIDEBAR_PANEL, SIDEBAR_RAIL};

mod about;
mod billing;
mod channels;
mod dialog;
mod drawer;
mod editors;
mod folder;
mod mcp;
mod notices;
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

/// 从画布顶栏打开帮助菜单
pub(crate) struct OpenCanvasHelp(pub BoundsCell);
impl EventEmitter<OpenCanvasHelp> for AppStore {}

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
    help_cell: BoundsCell,
    /// 侧栏面板与账户卡在窗口中的下沿，通知与账户菜单据此定位
    panel_cell: BoundsCell,
    card_cell: BoundsCell,
    notices: Entity<notices::Notices>,
    notifying: bool,
    menu: Option<(Entity<MenuView>, Subscription)>,
    /// 打开的是帮助菜单，否则是账户菜单
    helping: bool,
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
        cx.subscribe(&store, |this, _, open: &OpenCanvasHelp, cx| {
            if this.canvas.is_some() {
                this.help_cell = open.0.clone();
                this.toggle_help(cx);
            }
        })
        .detach();
        cx.subscribe(&store, |this, _, _: &crate::store::OpenLibrary, cx| this.request(Request::Dialog(Tab::Folder), cx)).detach();
        cx.subscribe(&store, |this, _, _: &crate::store::OpenTeam, cx| this.request(Request::Dialog(Tab::Team), cx)).detach();
        cx.subscribe(&store, |this, _, _: &crate::store::TeamsChanged, cx| this.load_teams(cx)).detach();

        #[cfg(target_os = "macos")]
        crate::platform::menu::attach_account(cx);

        let notices = cx.new(|cx| notices::Notices::new(store.clone(), cx));
        let mut footer = Self {
            store,
            sign_out,
            teams: Vec::new(),
            loading_teams: None,
            in_project: false,
            canvas: None,
            account_cell: BoundsCell::default(),
            help_cell: BoundsCell::default(),
            panel_cell: BoundsCell::default(),
            card_cell: BoundsCell::default(),
            notices,
            notifying: false,
            menu: None,
            helping: false,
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
        self.help_cell = BoundsCell::default();
        self.dialog = None;
        self.request = None;
        #[cfg(target_os = "macos")]
        crate::platform::menu::refresh(cx);
        self.menu = None;
        self.drawer = false;
        self.notifying = false;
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
        self.helping = false;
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

    fn toggle_help(&mut self, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return self.close_menu(cx);
        }

        let entries = self.support_entries(cx);
        let view = cx.new(|_| MenuView::new(entries, 220.));
        let subscription = cx.subscribe(&view, |this, _, _: &MenuEvent, cx| this.close_menu(cx));

        self.drawer = false;
        self.helping = true;
        self.menu = Some((view, subscription));
        cx.notify();
    }

    fn toggle_notices(&mut self, cx: &mut Context<Self>) {
        self.notifying = !self.notifying;
        self.menu = None;
        self.drawer = false;
        if self.notifying {
            self.notices.update(cx, |notices, cx| notices.load(cx));
        }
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
                    if this.menu.is_some() && !this.helping {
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

    /// 积分按钮：在项目里打开项目的积分抽屉，否则打开账户的用量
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

    /// 帮助、反馈、使用条款与隐私政策
    fn support_entries(&self, cx: &mut Context<Self>) -> Vec<Entry> {
        let me = cx.entity().downgrade();
        let store = self.store.read(cx);
        let site = store.client.site().clone();
        let page = |path: &'static str| {
            let site = site.clone();

            move |_: &mut Window, cx: &mut App| {
                if let Ok(url) = site.join(path) {
                    cx.open_url(url.as_str());
                }
            }
        };
        let feedback = store.acct.support.as_ref().map_or_else(|| "mailto:support@shotpoet.ai".to_owned(), |links| links.feedback.clone());
        let mut entries = vec![Entry::Item(Item::new(t("nav.support.help"), page("/help")).icon("help"))];

        if !feedback.is_empty() {
            entries.push(Entry::Item(Item::new(t("nav.support.feedback"), move |_, cx| cx.open_url(&feedback)).icon("feedback")));
        }
        entries.extend([
            Entry::Separator,
            Entry::Item(Item::new(t("nav.support.terms"), page("/terms.html")).icon("terms")),
            Entry::Item(Item::new(t("nav.support.privacy"), page("/privacy.html")).icon("privacy")),
            Entry::Item(
                Item::new(t("menu.about"), move |_, cx| {
                    let _ = me.update(cx, |footer, cx| footer.request(Request::Dialog(Tab::About), cx));
                })
                .icon("info"),
            ),
        ]);

        entries
    }

    fn menu_entries(&self, cx: &mut Context<Self>) -> Vec<Entry> {
        let me = cx.entity().downgrade();
        let store = self.store.clone();
        let site = self.store.read(cx).client.site().clone();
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

        let header = {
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
                    .child(avatar(36., &name, store.acct.avatar.clone(), Tone::Primary, p))
                    .child(div().min_w_0().child(div().truncate().t_body_strong().child(name)).child(
                        div().truncate().t_caption().text_color(p.tertiary).child(
                            store.account.workspace.as_ref().map_or_else(|| t("desktop.account.personal"), |team| team.name.clone()),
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
                    .bg(p.well())
                    .child(
                        div()
                            .id("menu-credit")
                            .h(px(16.))
                            .h_flex()
                            .items_center()
                            .gap(px(2.))
                            .cursor_pointer()
                            .t_caption_strong()
                            .child(div().flex_1().child(t("desktop.account.balance")))
                            .child(icon("credit-solid", 14, p.accent))
                            .child(div().mr(px(2.)).t_body().tabular().text_color(p.secondary).child(credits))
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

        let canvas = self.canvas.clone();
        let logout = self.sign_out.clone();
        let sign_out = Rc::new(move |cx: &mut App| leave_for_account(canvas.as_ref(), logout.clone(), cx));

        let billing = store.read(cx).can_manage_billing();
        let mut entries = vec![header, credit];
        entries.extend(self.workspace_menu(cx));
        entries.push(Entry::Item(Item::new(t("desktop.account.profile"), open_tab(Tab::Profile)).icon("menu-profile")));
        if billing {
            entries.push(Entry::Item(Item::new(t("desktop.account.billing"), open_tab(Tab::Billing)).icon("menu-billing")));
        }
        entries.extend([
            Entry::Submenu {
                icon: Some("menu-appearance"),
                label: t("desktop.account.appearance").into(),
                trail: Some(t(&format!("nav.themes.{}", theme::preference().code())).into()),
                width: 196.,
                entries: themes,
            },
            Entry::Submenu {
                icon: Some("globe"),
                label: t("common.language").into(),
                trail: Some(i18n::language().label().into()),
                width: 196.,
                entries: languages,
            },
            Entry::Item(Item::new(t("desktop.account.settings"), open_tab(Tab::Folder)).icon("menu-settings")),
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

    /// 新版本：收起的侧栏显示下载图标，展开时显示版本号
    fn update_notice(&self, p: Palette, expansion: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release = self.store.read(cx).acct.update.clone()?;
        let label = i18n::t_with("desktop.update.download", &[("version", release.version.clone())]);

        Some(
            rail_row("update-notice", expansion, ROW)
                .bg(p.accent.opacity(0.08))
                .wash(p.accent.opacity(0.16))
                .child(rail_icon("download", 20., expansion, p.accent))
                .children(reveal(expansion, ROW, || {
                    div().h_flex().items_center().pr(px(8.)).t_small().text_color(p.primary).child(div().truncate().child(label.clone()))
                }))
                .when(expansion < 0.5, |row| row.tooltip(tooltip::text(label)))
                .on_click(move |_, _, cx| cx.open_url(&release.page))
                .into_any_element(),
        )
    }

    /// 通知与帮助
    fn tools(&self, p: Palette, expansion: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |id: &'static str, glyph: &'static str, label: String, active: bool| {
            let tip = label.clone();

            rail_row(id, expansion, ROW)
                .rounded(px(8.))
                .when(active, |row| row.bg(p.chosen()))
                .when(!active, |row| row.wash_press(p.alpha1, p.alpha2))
                .child(rail_icon(glyph, 20., expansion, if active { p.primary } else { p.secondary }))
                .children(reveal(expansion, ROW, || {
                    div()
                        .h_flex()
                        .items_center()
                        .pr(px(12.))
                        .text_size(px(15.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if active { p.primary } else { p.secondary })
                        .child(div().truncate().child(label))
                }))
                .when(expansion < 0.5 && !active, |row| row.tooltip(tooltip::text(tip)))
        };

        div()
            .v_flex()
            .gap(px(8.))
            .child(
                row("sidebar-notices", "nav-bell", t("desktop.notice.title"), self.notifying)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.toggle_notices(cx))),
            )
            .child(
                row("sidebar-help", "nav-help", t("desktop.sidebar.help"), self.menu.is_some() && self.helping)
                    .child(self.help_cell.track())
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.toggle_help(cx))),
            )
    }

    /// 账户：收起时头像下方为积分，展开时头像右侧为名称与积分；点击打开账户菜单，点击积分打开用量
    fn account_block(&self, p: Palette, expansion: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, credits, image) = {
            let store = self.store.read(cx);

            (account_name(&store.account.name, &store.account.email), store.spendable_credits(), store.acct.avatar.clone())
        };
        let open = self.menu.is_some() && !self.helping;
        let credits = crate::ui::motion::tween_int(window, "rail-credits", credits);
        let shrink = 1. - expansion;
        let pill = |id: &'static str| {
            div()
                .id(id)
                .absolute()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .tabular()
                .text_color(p.secondary)
                .cursor_pointer()
                .hover(|pill| pill.text_color(p.primary))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_credits(cx);
                    }),
                )
        };

        div().relative().h(px(ACCOUNT)).flex_none().child(
            div()
                .id("account")
                .absolute()
                .top_0()
                .left(px(-4. * shrink))
                .h(px(ACCOUNT))
                .w(px(44. + (132.) * expansion))
                .rounded(px(10.))
                .cursor_pointer()
                .map(|card| match open {
                    true => card.bg(p.chosen()),
                    false => card.bg(p.well().opacity(expansion)).wash(p.alpha1),
                })
                .child(self.account_cell.track())
                .child(div().absolute().left(px(6. + 4. * expansion)).top(px(2. + 9. * expansion)).child(avatar(
                    32.,
                    &name,
                    image,
                    Tone::Primary,
                    p,
                )))
                .when(expansion < 0.5, |card| {
                    card.child(
                        pill("credits")
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(38.))
                            .h(px(12.))
                            .justify_center()
                            .gap(px(2.))
                            .text_size(px(9.))
                            .line_height(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .opacity(1. - expansion * 2.)
                            .child(icon("credit-solid", 12, p.accent))
                            .child(brief_credits(credits)),
                    )
                })
                .children(reveal(expansion, 50., || {
                    div()
                        .child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .left_0()
                                .right(px(28.))
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.primary)
                                .child(name.clone()),
                        )
                        .child(
                            pill("credits-line")
                                .left_0()
                                .top(px(30.))
                                .h(px(16.))
                                .gap(px(4.))
                                .t_caption()
                                .child(icon("credit-solid", 12, p.accent))
                                .child(i18n::t_with("common.creditCount", &[("count", i18n_number(credits))])),
                        )
                        .child(div().absolute().top(px(19.)).right(px(12.)).child(icon("chevron-down", 16, p.primary)))
                }))
                .when(expansion < 0.5 && !open, |card| card.tooltip(tooltip::text(name.clone())))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.toggle_menu(cx))),
        )
    }
}

/// 侧栏底部各行的高度
const ROW: f32 = 36.;
/// 账户卡的高度
const ACCOUNT: f32 = 54.;
/// 弹层与触发行的距离：越过面板的内边距后再留 8
const PANEL_GAP: f32 = 20.;

/// 侧栏里的积分：一万以内写全，以上取一位小数的 k 与 m
fn brief_credits(value: i64) -> String {
    let short = |value: f64, unit: &str| format!("{}{unit}", format!("{:.1}", (value * 10.).floor() / 10.).trim_end_matches(".0"));

    match value {
        ..10_000 => value.to_string(),
        10_000..1_000_000 => short(value as f64 / 1_000., "k"),
        _ => short(value as f64 / 1_000_000., "m"),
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

        let menu = self.menu.as_ref().map(|(view, _)| {
            let me = cx.entity().downgrade();

            let (side, gap) = if self.canvas.is_some() { (Side::Below, 8.) } else { (Side::Right, PANEL_GAP) };
            let cell = match (self.helping, self.canvas.is_some()) {
                (true, _) => &self.help_cell,
                (_, true) => &self.account_cell,
                _ => &self.card_cell,
            };
            popup(window, cx, cell.get(), Place::new(side, Align::End, gap).menu(), view.clone(), move |_, cx| {
                let _ = me.update(cx, |footer, cx| footer.close_menu(cx));
            })
        });
        let notices = self.notifying.then(|| {
            let me = cx.entity().downgrade();

            popup(window, cx, self.panel_cell.get(), Place::new(Side::Right, Align::End, 8.).menu(), self.notices.clone(), move |_, cx| {
                let _ = me.update(cx, |footer, cx| {
                    footer.notifying = false;
                    cx.notify();
                });
            })
        });
        let drawer = self.drawer.then(|| {
            let me = cx.entity().downgrade();
            let content = drawer::view(&self.store, p, cx);

            popup(window, cx, self.card_cell.get(), Place::new(Side::Right, Align::End, PANEL_GAP), content, move |_, cx| {
                let _ = me.update(cx, |footer, cx| {
                    footer.drawer = false;
                    cx.notify();
                });
            })
        });
        let dialog = self.dialog.as_ref().map(|(dialog, _)| {
            let me = cx.entity().downgrade();

            crate::ui::dialog::modal(window, p, dialog.clone(), move |window, cx| {
                let _ = me.update(cx, |_, cx| crate::ui::dialog::leave_in(window, cx, |this, _, cx| this.dismiss_dialog(cx)));
            })
        });

        if self.canvas.is_some() {
            return div().absolute().children(menu).children(dialog);
        }

        let expansion = Layout::expansion(window, cx);
        let width = SIDEBAR_RAIL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion;

        div()
            .relative()
            .v_flex()
            .flex_none()
            .gap(px(8.))
            .child(div().absolute().left(px(-12.)).w(px(width)).top_0().bottom(px(-12.)).child(self.panel_cell.track()))
            .child(div().absolute().left(px(-4.)).w(px(44. + 136. * expansion)).top_0().bottom(px(-6.)).child(self.card_cell.track()))
            .children(self.update_notice(p, expansion, cx))
            .child(self.tools(p, expansion, cx))
            .child(div().mt(px(8.)).child(self.account_block(p, expansion, window, cx)))
            .children(notices)
            .children(menu)
            .children(drawer)
            .children(dialog)
    }
}
