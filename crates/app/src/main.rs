// Windows 的正式版是图形程序，不带控制台窗口
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod assets;
mod canvas;
mod chat;
mod editors;
mod i18n;
mod images;
mod login;
mod pages;
mod platform;
mod root;
mod shell;
mod stages;
mod store;
mod studio;
mod theme;
mod ui;
mod workspace;

use gpui_kit::*;
use platform::single_instance::{self, Message, Startup};
use shotpoet_core::{auth, config, paths};

/// 命令行 `--version`：输出版本号后退出
fn print_version() {
    let text = format!("ShotPoet {}\n", env!("CARGO_PKG_VERSION"));

    // Windows 的正式版没有控制台：接上父进程的控制台再输出
    #[cfg(windows)]
    {
        use std::io::Write as _;

        unsafe extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }

        // ATTACH_PARENT_PROCESS
        if unsafe { AttachConsole(u32::MAX) } != 0
            && let Ok(mut console) = std::fs::OpenOptions::new().write(true).open("CONOUT$")
        {
            let _ = console.write_all(text.as_bytes());
            return;
        }
    }

    print!("{text}");
}

/// 单实例：安装版默认启用；调试构建默认不启用（多个工作目录会同时运行调试版），设置 `SHOTPOET_SINGLE_INSTANCE=1` 可启用
fn single_instance_enabled() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("SHOTPOET_SINGLE_INSTANCE").is_some_and(|value| !value.is_empty() && value != "0")
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();

    if let Some(status) = shotpoet_engine::studio::worker(&arguments[1..]) {
        std::process::exit(status);
    }

    if arguments.len() == 2 && arguments[1] == shotpoet_motion::WORKER {
        shotpoet_motion::run_worker();
        return;
    }

    if arguments.iter().skip(1).any(|argument| matches!(argument.as_str(), "--version" | "-v" | "-V")) {
        print_version();
        return;
    }

    paths::init_from_arguments(&arguments);
    platform::crash::install();

    let (messages, inbox) = futures::channel::mpsc::unbounded::<Message>();

    // 已有实例在运行时，把命令行（含 shotpoet:// 链接）交给它并退出
    let _instance = if single_instance_enabled() {
        let forwarded = messages.clone();

        match single_instance::acquire(&paths::data_dir(), &arguments, move |message| {
            let _ = forwarded.unbounded_send(message);
        }) {
            Startup::Primary(guard) => Some(guard),
            Startup::Forwarded => return,
        }
    } else {
        None
    };

    platform::protocol::register();

    let app = gpui_kit::application().with_assets(assets::Assets::new());
    #[cfg(target_os = "macos")]
    platform::terminate::install();
    #[cfg(target_os = "macos")]
    let raise = {
        let sender = messages.clone();
        let raise = move || {
            let _ = sender.unbounded_send(Message::Raise);
        };
        let reopen = raise.clone();
        app.on_reopen(move |_| reopen());
        raise
    };

    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = messages.unbounded_send(Message::Link(url));
        }
    });

    app.run(move |cx| {
        gpui_kit::init(cx);
        studio::init(cx);
        canvas::bind_keys(cx);
        cx.set_global(theme::Theme::of(cx.window_appearance()));
        cx.set_global(editors::Settings::load());
        theme::sync_components(cx);
        theme::load_fonts(cx);

        // 开发时按需在运行期登记深链接协议；安装包由系统在安装时登记
        cx.register_url_scheme(config::LINK_SCHEME).detach();

        #[cfg(target_os = "macos")]
        platform::menu::init(cx, raise);

        let opened = open_main_window(cx);

        // 启动参数里的深链接（Windows 与 Linux 经命令行传入）
        let launch: Vec<String> = arguments.iter().filter(|argument| auth::is_link(argument)).cloned().collect();

        cx.spawn(async move |cx| {
            use futures::StreamExt as _;

            let handles = |(window, root): (_, Entity<root::Root>)| (window, root.downgrade());
            let Ok((mut window, mut root)) = opened.await.map(handles) else { return };

            let mut inbox = inbox;
            for link in launch {
                let _ = root.update(cx, |this, cx| this.handle_link(&link, cx));
            }

            while let Some(message) = inbox.next().await {
                // macOS 关闭最后一个窗口后进程仍在运行，按接收顺序处理重新打开和深链接
                if cfg!(target_os = "macos") && root.upgrade().is_none() {
                    let Ok(reopened) = cx.update(open_main_window).await else { continue };
                    (window, root) = handles(reopened);
                }

                match message {
                    Message::Link(link) => {
                        if root.update(cx, |this, cx| this.handle_link(&link, cx)).is_err() {
                            break;
                        }
                    }
                    // Dock 或另一个实例请求显示主窗口
                    Message::Raise => {
                        #[cfg(target_os = "macos")]
                        if !platform::menu::can_activate() {
                            continue;
                        }
                        let _ = window.update(cx, |_, window, _| window.activate_window());
                        cx.update(|cx| cx.activate(true));
                    }
                }
            }
        })
        .detach();
    });
}

fn open_main_window(cx: &mut App) -> Task<Result<(AnyWindowHandle, Entity<root::Root>)>> {
    // 界面驱动可在离屏窗口内验证多个客户端
    let hidden = cfg!(all(feature = "driver", debug_assertions))
        && std::env::var_os("GPUI_KIT_DRIVER").is_some()
        && std::env::var_os("SHOTPOET_DRIVER_HIDDEN").is_some_and(|value| value == "1");
    if hidden {
        shotpoet_player::silence();
        shotpoet_engine::silence();
    }

    shotpoet_engine::set_dir(store::cache_dir().join("engine"));

    // 窗口坐标可以相对于显示器，恢复时一并核对显示器标识
    let saved = workspace::layout::Layout::load().window.and_then(|rect| {
        if rect.width < 1024. || rect.height < 640. {
            return None;
        }
        let bounds = Bounds::new(point(px(rect.x), px(rect.y)), size(px(rect.width), px(rect.height)));
        // 休眠时 macOS 的活动显示器列表可能为空，隐藏驱动可直接指定全局坐标
        #[cfg(target_os = "macos")]
        if hidden && rect.display.is_none() {
            return Some((None, bounds));
        }
        let display = cx.displays().into_iter().find(|display| {
            rect.display.as_ref().is_none_or(|id| display.uuid().is_ok_and(|uuid| uuid.to_string() == *id))
                && display.bounds().intersects(&bounds)
        })?;
        Some((Some(display.id()), bounds))
    });
    let (display_id, bounds) = saved.unwrap_or_else(|| {
        let primary = cx.primary_display().map(|display| display.id());
        (primary, Bounds::centered(primary, size(px(1280.), px(800.)), cx))
    });

    let options = WindowOptions {
        display_id,
        show: !hidden,
        focus: !hidden,
        titlebar: Some(TitlebarOptions {
            title: Some("ShotPoet".into()),
            appears_transparent: true,
            traffic_light_position: Some(workspace::chrome::lights_at(1.)),
        }),
        window_min_size: Some(size(px(1024.), px(640.))),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| root::Root::new(window, cx)))
}
