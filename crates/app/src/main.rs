// Windows 的正式版是图形程序，不带控制台窗口
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod assets;
mod canvas;
mod chat;
mod i18n;
mod images;
mod login;
mod pages;
mod platform;
mod root;
mod shell;
mod stages;
mod store;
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
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = messages.unbounded_send(Message::Link(url));
        }
    });

    app.run(move |cx| {
        gpui_kit::init(cx);
        cx.set_global(theme::Theme::of(cx.window_appearance()));
        theme::sync_components(cx);

        // 开发时按需在运行期登记深链接协议；安装包由系统在安装时登记
        cx.register_url_scheme(config::LINK_SCHEME).detach();

        // 记住的窗口位置与大小：仍在某块显示器内时沿用，否则居中
        let saved = workspace::layout::Layout::load().window.filter(|rect| {
            let bounds = Bounds::new(point(px(rect.x), px(rect.y)), size(px(rect.width), px(rect.height)));
            rect.width >= 1024. && rect.height >= 640. && cx.displays().iter().any(|display| display.bounds().intersects(&bounds))
        });
        let bounds = match saved {
            Some(rect) => Bounds::new(point(px(rect.x), px(rect.y)), size(px(rect.width), px(rect.height))),
            None => Bounds::centered(cx.primary_display().map(|display| display.id()), size(px(1280.), px(800.)), cx),
        };

        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("ShotPoet".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(20.), px(19.))),
            }),
            window_min_size: Some(size(px(1024.), px(640.))),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        let opened = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| root::Root::new(window, cx)));

        // 启动参数里的深链接（Windows 与 Linux 经命令行传入）
        let launch: Vec<String> = arguments.iter().filter(|argument| auth::is_link(argument)).cloned().collect();

        cx.spawn(async move |cx| {
            use futures::StreamExt as _;

            let Ok((window, root)) = opened.await else { return };
            let root = root.downgrade();

            let mut inbox = inbox;
            for link in launch {
                let _ = root.update(cx, |this, cx| this.handle_link(&link, cx));
            }

            while let Some(message) = inbox.next().await {
                match message {
                    Message::Link(link) => {
                        if root.update(cx, |this, cx| this.handle_link(&link, cx)).is_err() {
                            break;
                        }
                    }
                    // 另一个实例启动过：把窗口带到前台
                    Message::Raise => {
                        let _ = window.update(cx, |_, window, _| window.activate_window());
                        cx.update(|cx| cx.activate(true));
                    }
                }
            }
        })
        .detach();
    });
}
