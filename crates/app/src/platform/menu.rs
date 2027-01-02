//! macOS 应用菜单、Dock 菜单与键盘操作

use gpui_kit::base::input;
use gpui_kit::*;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWindow};
use objc2_foundation::NSString;
use shotpoet_core::{config, update};

use crate::account::{Footer, Tab};
use crate::i18n::t;
use crate::pages::nav;
use crate::workspace::layout::Layout;

actions!(
    shotpoet,
    [
        About,
        Settings,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        NewProject,
        OpenLibrary,
        CloseWindow,
        ToggleSidebar,
        GoHome,
        GoProjects,
        GoAssets,
        GoRecycle,
        GoEditing,
        FullScreen,
        Minimize,
        Zoom,
        ShowWindow,
        Help,
        ReleaseNotes
    ]
);

struct Account(WeakEntity<Footer>);
impl Global for Account {}

/// 账户弹窗由当前工作区的侧栏承载
pub fn attach_account(cx: &mut Context<Footer>) {
    cx.set_global(Account(cx.weak_entity()));
    cx.on_release(|_, cx| refresh(cx)).detach();
    refresh(cx);
}

fn account(cx: &App) -> Option<Entity<Footer>> {
    cx.try_global::<Account>()?.0.upgrade()
}

fn sidebar(cx: &App) -> Option<Entity<Footer>> {
    account(cx).filter(|footer| footer.read(cx).has_sidebar())
}

fn show_tab(tab: Tab, cx: &mut App) {
    if let Some(footer) = account(cx) {
        footer.update(cx, |footer, cx| footer.show_tab(tab, cx));
        cx.defer(|cx| cx.dispatch_action(&ShowWindow));
    }
}

/// 打开导航页，专业剪辑与账户弹窗打开时不响应
fn visit(index: usize, cx: &mut App) {
    if sidebar(cx).is_some() && crate::studio::active(cx).is_none() {
        nav::go_page(index, cx);
    }
}

/// 后台界面驱动禁止激活应用
pub fn can_activate() -> bool {
    MainThreadMarker::new()
        .is_some_and(|mtm| NSApplication::sharedApplication(mtm).activationPolicy() == NSApplicationActivationPolicy::Regular)
}

/// 在主线程的下一轮事件中操作当前窗口，包括系统的「关于」面板
fn with_key_window(cx: &App, action: impl FnOnce(&NSWindow) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    if let Some(window) = app.keyWindow().or_else(|| app.mainWindow()) {
        cx.foreground_executor().spawn(async move { action(&window) }).detach();
    }
}

pub fn init(cx: &mut App, raise: impl Fn() + 'static) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", NewProject, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("ctrl-cmd-s", ToggleSidebar, None),
        KeyBinding::new("cmd-1", GoHome, None),
        KeyBinding::new("cmd-2", GoProjects, None),
        KeyBinding::new("cmd-3", GoEditing, None),
        KeyBinding::new("cmd-4", GoAssets, None),
        KeyBinding::new("cmd-5", GoRecycle, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-shift-/", Help, None),
        KeyBinding::new("cmd-x", input::Cut, Some("EditingStage")),
        KeyBinding::new("cmd-c", input::Copy, Some("EditingStage")),
        KeyBinding::new("cmd-v", input::Paste, Some("EditingStage")),
        KeyBinding::new("cmd-z", input::Undo, Some("EditingStage")),
        KeyBinding::new("cmd-shift-z", input::Redo, Some("EditingStage")),
        KeyBinding::new("cmd-a", input::SelectAll, Some("EditingStage")),
    ]);

    cx.on_action(|_: &About, cx| {
        if account(cx).is_some() {
            return show_tab(Tab::About, cx);
        }
        cx.foreground_executor()
            .spawn(async {
                if let Some(mtm) = MainThreadMarker::new() {
                    NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
                }
            })
            .detach();
    })
    .on_action(|_: &Settings, cx| show_tab(Tab::Profile, cx))
    .on_action(|_: &Hide, cx| cx.hide())
    .on_action(|_: &HideOthers, cx| cx.hide_other_apps())
    .on_action(|_: &ShowAll, cx| cx.unhide_other_apps())
    .on_action(|_: &Quit, cx| crate::root::Root::quit(cx))
    .on_action(|_: &NewProject, cx| {
        if let Some(footer) = sidebar(cx) {
            footer.update(cx, Footer::dismiss_dialog);
            nav::new_project(None, cx);
            cx.defer(|cx| cx.dispatch_action(&ShowWindow));
        }
    })
    .on_action(|_: &OpenLibrary, cx| show_tab(Tab::Folder, cx))
    .on_action(|_: &CloseWindow, cx| with_key_window(cx, |window| window.performClose(None)))
    .on_action(|_: &ToggleSidebar, cx| {
        if sidebar(cx).is_some() {
            Layout::toggle_sidebar(cx);
        }
    })
    .on_action(|_: &GoHome, cx| visit(0, cx))
    .on_action(|_: &GoProjects, cx| visit(1, cx))
    .on_action(|_: &GoEditing, cx| visit(2, cx))
    .on_action(|_: &GoAssets, cx| visit(3, cx))
    .on_action(|_: &GoRecycle, cx| visit(4, cx))
    .on_action(|_: &FullScreen, cx| with_key_window(cx, |window| window.toggleFullScreen(None)))
    .on_action(|_: &Minimize, cx| with_key_window(cx, |window| window.performMiniaturize(None)))
    .on_action(|_: &Zoom, cx| with_key_window(cx, |window| window.performZoom(None)))
    .on_action(move |_: &ShowWindow, _| raise())
    .on_action(|_: &Help, cx| {
        let mut site = config::site();
        site.set_path("/help");
        cx.open_url(site.as_str());
    })
    .on_action(|_: &ReleaseNotes, cx| cx.open_url(&format!("https://github.com/{}/releases", update::REPOSITORY)));

    refresh(cx);
}

pub fn refresh(cx: &mut App) {
    cx.defer(|cx| install(cx, account(cx).is_some(), sidebar(cx).is_some()));
}

fn install(cx: &App, signed_in: bool, has_sidebar: bool) {
    let settings = || MenuItem::action(t("menu.settings"), Settings);
    let new_project = || MenuItem::action(t("agent.projects.new"), NewProject);
    let library = || MenuItem::action(t("nav.folder"), OpenLibrary);
    let show = || MenuItem::action(t("menu.showWindow"), ShowWindow);
    let help = || MenuItem::action(t("menu.help"), Help);

    let mut app = vec![MenuItem::action(t("menu.about"), About)];
    let mut file = Vec::new();
    let mut view = Vec::new();
    let mut dock = vec![show()];
    if signed_in {
        app.extend([MenuItem::separator(), settings()]);
        dock.push(MenuItem::separator());
        if has_sidebar {
            file.push(new_project());
            dock.push(new_project());
            view.extend([
                MenuItem::action(t("desktop.nav.home"), GoHome),
                MenuItem::action(t("desktop.nav.projects"), GoProjects),
                MenuItem::action(t("nav.editing"), GoEditing),
                MenuItem::action(t("desktop.nav.assets"), GoAssets),
                MenuItem::action(t("desktop.nav.recycle"), GoRecycle),
                MenuItem::separator(),
                MenuItem::action(t("menu.sidebar"), ToggleSidebar),
                MenuItem::separator(),
            ]);
        }
        file.extend([library(), MenuItem::separator()]);
        dock.extend([library(), settings()]);
    } else {
        dock.push(help());
    }

    app.extend([
        MenuItem::separator(),
        MenuItem::submenu(Menu::new(t("menu.services"))),
        MenuItem::separator(),
        MenuItem::action(t("menu.hide"), Hide),
        MenuItem::action(t("menu.hideOthers"), HideOthers),
        MenuItem::action(t("menu.showAll"), ShowAll),
        MenuItem::separator(),
        MenuItem::action(t("menu.quit"), Quit),
    ]);
    file.push(MenuItem::action(t("menu.close"), CloseWindow));
    view.push(MenuItem::action(t("menu.fullScreen"), FullScreen));

    cx.set_menus([
        Menu::new("ShotPoet").items(app),
        Menu::new(t("menu.file")).items(file),
        Menu::new(t("menu.edit")).items([
            MenuItem::os_action(t("menu.undo"), input::Undo, OsAction::Undo),
            MenuItem::os_action(t("menu.redo"), input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t("menu.cut"), input::Cut, OsAction::Cut),
            MenuItem::os_action(t("menu.copy"), input::Copy, OsAction::Copy),
            MenuItem::os_action(t("menu.paste"), input::Paste, OsAction::Paste),
            MenuItem::separator(),
            MenuItem::os_action(t("menu.selectAll"), input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(t("menu.view")).items(view),
        Menu::new(t("menu.window")).items([
            MenuItem::action(t("menu.minimize"), Minimize),
            MenuItem::action(t("menu.zoom"), Zoom),
            MenuItem::separator(),
            show(),
        ]),
        Menu::new(t("nav.support.help")).items([help(), MenuItem::action(t("nav.support.whatsNew"), ReleaseNotes)]),
    ]);
    cx.set_dock_menu(dock);

    // 将本地化后的子菜单交给 AppKit 管理服务、窗口列表与帮助搜索
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let Some(bar) = app.mainMenu() else { return };
    let submenu = |key| bar.itemWithTitle(&NSString::from_str(&t(key)))?.submenu();
    app.setWindowsMenu(submenu("menu.window").as_deref());
    app.setHelpMenu(submenu("nav.support.help").as_deref());
    if let Some(application) = bar.itemAtIndex(0).and_then(|item| item.submenu()) {
        let services = application.itemWithTitle(&NSString::from_str(&t("menu.services"))).and_then(|item| item.submenu());
        app.setServicesMenu(services.as_deref());
    }
}
