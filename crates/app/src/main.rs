mod assets;
mod i18n;
mod images;
mod account;
mod chat;
mod pages;
mod stages;
mod workspace;
mod login;
mod root;
mod shell;
mod store;
mod theme;
mod ui;

use gpui_kit::*;
use shotpoet_core::{auth, config};

fn main() {
    let (links, inbox) = futures::channel::mpsc::unbounded::<String>();

    let app = gpui_kit::application().with_assets(assets::Assets::new());
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = links.unbounded_send(url);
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
            titlebar: Some(TitlebarOptions { title: Some("ShotPoet".into()), appears_transparent: true, traffic_light_position: Some(point(px(20.), px(19.))) }),
            window_min_size: Some(size(px(1024.), px(640.))),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        let opened = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| root::Root::new(window, cx)));

        // 启动参数里的深链接（Windows 与 Linux 经命令行传入）
        let launch: Vec<String> = std::env::args().filter(|argument| auth::is_link(argument)).collect();

        cx.spawn(async move |cx| {
            use futures::StreamExt as _;

            let Ok((_, root)) = opened.await else { return };
            let root = root.downgrade();

            let mut inbox = inbox;
            for link in launch {
                let _ = root.update(cx, |this, cx| this.handle_link(&link, cx));
            }

            while let Some(link) = inbox.next().await {
                if root.update(cx, |this, cx| this.handle_link(&link, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    });
}
