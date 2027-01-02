//! 账户管理弹窗：900 x 600，左侧 220 宽的导航，右侧为当前分页

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::about::AboutPanel;
use super::billing::BillingPanel;
use super::channels::ChannelsPanel;
use super::editors::EditorsPanel;
use super::folder::FolderPanel;
use super::mcp::McpPanel;
use super::profile::ProfilePanel;
use super::referral::ReferralPanel;
use super::team::TeamPanel;
use super::usage::UsagePanel;
use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Profile,
    Usage,
    Billing,
    Team,
    Referral,
    Mcp,
    Folder,
    Editors,
    Channels,
    About,
}

impl Tab {
    pub const ALL: [Tab; 10] =
        [Tab::Profile, Tab::Usage, Tab::Billing, Tab::Team, Tab::Referral, Tab::Mcp, Tab::Folder, Tab::Editors, Tab::Channels, Tab::About];

    fn accessible(self, store: &AppStore) -> Self {
        match self {
            Self::Usage | Self::Billing if !store.can_manage_billing() => Self::Team,
            Self::Channels if store.account.workspace.is_some() => Self::Profile,
            Self::Mcp if !store.mcp_enabled() => Self::Profile,
            tab => tab,
        }
    }

    /// 语言包 `account.tabs` 中的键
    pub fn key(self) -> &'static str {
        match self {
            Tab::Profile => "profile",
            Tab::Usage => "usage",
            Tab::Billing => "billing",
            Tab::Team => "team",
            Tab::Referral => "referral",
            Tab::Mcp => "mcp",
            Tab::Folder => "folder",
            Tab::Editors => "editors",
            Tab::Channels => "channels",
            Tab::About => "about",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::Profile => "profile",
            Tab::Usage => "usage",
            Tab::Billing => "billing",
            Tab::Team => "group",
            Tab::Referral => "referral",
            Tab::Mcp => "cube",
            Tab::Folder => "download",
            Tab::Editors => "agent-editing",
            Tab::Channels => "layers",
            Tab::About => "info",
        }
    }
}

pub enum DialogEvent {
    Close,
}

impl EventEmitter<DialogEvent> for AccountDialog {}

pub struct AccountDialog {
    store: Entity<AppStore>,
    tab: Tab,
    focus: FocusHandle,
    profile: Entity<ProfilePanel>,
    usage: Entity<UsagePanel>,
    billing: Entity<BillingPanel>,
    team: Entity<TeamPanel>,
    referral: Entity<ReferralPanel>,
    mcp: Entity<McpPanel>,
    folder: Entity<FolderPanel>,
    editors: Entity<EditorsPanel>,
    channels: Entity<ChannelsPanel>,
    about: Entity<AboutPanel>,
}

impl AccountDialog {
    pub fn new(store: Entity<AppStore>, tab: Tab, canvas: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let tab = tab.accessible(store.read(cx));

        let mut this = Self {
            tab,
            focus: cx.focus_handle(),
            profile: cx.new(|cx| ProfilePanel::new(store.clone(), window, cx)),
            usage: cx.new(|cx| UsagePanel::new(store.clone(), window, cx)),
            billing: cx.new(|cx| BillingPanel::new(store.clone(), cx)),
            team: cx.new(|cx| TeamPanel::new(store.clone(), canvas, cx)),
            referral: cx.new(|cx| ReferralPanel::new(store.clone(), window, cx)),
            mcp: cx.new(|cx| McpPanel::new(store.clone(), window, cx)),
            folder: cx.new(|cx| FolderPanel::new(store.clone(), window, cx)),
            editors: cx.new(EditorsPanel::new),
            channels: cx.new(|cx| ChannelsPanel::new(store.clone(), window, cx)),
            about: cx.new(|_| AboutPanel),
            store,
        };

        this.enter(tab, cx);
        window.focus(&this.focus, cx);

        this
    }

    pub fn select(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let tab = tab.accessible(self.store.read(cx));
        if self.tab == Tab::Mcp && tab != Tab::Mcp {
            self.mcp.update(cx, |panel, cx| panel.close(cx));
        }
        self.tab = tab;
        self.enter(tab, cx);
        cx.notify();
    }

    /// 进入分页时读取它的数据
    fn enter(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| match tab {
            Tab::Profile => {
                store.load_profile(cx);
                store.load_devices(cx);
            }
            Tab::Usage => {
                store.load_lots(cx);
                store.load_models(cx);
            }
            Tab::Billing => store.load_orders(1, cx),
            Tab::Team => store.load_profile(cx),
            Tab::Referral => store.load_referral(1, cx),
            Tab::Mcp => store.load_tokens(cx),
            Tab::Folder => store.load_recent_roots(cx),
            Tab::Editors | Tab::About => {}
            Tab::Channels => {
                store.load_channels(cx);
                store.load_models(cx);
            }
        });

        match tab {
            Tab::Usage => self.usage.update(cx, |panel, cx| panel.reset(cx)),
            Tab::Billing => self.billing.update(cx, |panel, _| panel.reset()),
            Tab::Team => self.team.update(cx, |panel, cx| panel.reload(cx)),
            Tab::Referral => self.referral.update(cx, |panel, _| panel.reset()),
            _ => {}
        }
    }

    fn visible(&self, cx: &App) -> Vec<Tab> {
        let store = self.store.read(cx);
        Tab::ALL.into_iter().filter(|tab| tab.accessible(store) == *tab).collect()
    }
}

impl Render for AccountDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        // 弹层关闭后焦点回到对话框，Esc 才能关闭它
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let size = window.viewport_size();
        let width = 900f32.min(f32::from(size.width) - 32.);
        let height = 600f32.min(f32::from(size.height) - 32.);
        let tabs = self.visible(cx);
        if !tabs.contains(&self.tab) {
            self.select(self.tab, cx);
        }
        let current = self.tab;

        let nav = div()
            .v_flex()
            .w(px(220.))
            .flex_none()
            .h_full()
            .px(px(16.))
            .pt(px(24.))
            .bg(p.background)
            .rounded_tl(px(20.))
            .rounded_bl(px(20.))
            .child(div().px(px(8.)).t_caption().text_color(p.tertiary).child(t("account.title")))
            .child(div().mt(px(8.)).v_flex().gap(px(4.)).children(tabs.into_iter().map(|tab| {
                div()
                    .id(("account-tab", tab as usize))
                    .h(px(36.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(12.))
                    .t_body()
                    .text_color(p.primary)
                    .cursor_pointer()
                    .when(tab == current, |item| item.bg(p.surface_pressed))
                    .when(tab != current, |item| item.wash(p.surface_hover))
                    .child(icon(tab.icon(), 20, p.primary))
                    .child(div().truncate().child(t(&format!("account.tabs.{}", tab.key()))))
                    .on_click(cx.listener(move |this, _, _, cx| this.select(tab, cx)))
            })));

        let content = match self.tab {
            Tab::Profile => self.profile.clone().into_any_element(),
            Tab::Usage => self.usage.clone().into_any_element(),
            Tab::Billing => self.billing.clone().into_any_element(),
            Tab::Team => self.team.clone().into_any_element(),
            Tab::Referral => self.referral.clone().into_any_element(),
            Tab::Mcp => self.mcp.clone().into_any_element(),
            Tab::Folder => self.folder.clone().into_any_element(),
            Tab::Editors => self.editors.clone().into_any_element(),
            Tab::Channels => self.channels.clone().into_any_element(),
            Tab::About => self.about.clone().into_any_element(),
        };

        div()
            .id("account-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    crate::ui::dialog::leave_in(window, cx, |_, _, cx| cx.emit(DialogEvent::Close));
                }
            }))
            .relative()
            .w(px(width))
            .h(px(height))
            .h_flex()
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(nav)
            .child(div().relative().flex_1().min_w_0().h_full().child(div().size_full().child(content).with_animation(
                ("tab-fade", self.tab as usize),
                Animation::new(std::time::Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                |element, t| element.opacity(t),
            )))
            .child(
                div()
                    .id("account-close")
                    .absolute()
                    .top(px(12.))
                    .right(px(12.))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .child(icon("close", 20, p.primary))
                    .on_click(
                        cx.listener(|_, _, window, cx| crate::ui::dialog::leave_in(window, cx, |_, _, cx| cx.emit(DialogEvent::Close))),
                    ),
            )
    }
}
