mod canvas;
mod editing;
mod images;
mod root;
mod workbench;

use gpui_kit::*;
use shotpoet_core::{auth, config};

fn main() {
    let (links, inbox) = futures::channel::mpsc::unbounded::<String>();

    let app = gpui_kit::application();
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = links.unbounded_send(url);
        }
    });

    app.run(move |cx| {
        gpui_kit::init(cx);

        // 开发时按需在运行期登记深链接协议；安装包由系统在安装时登记
        cx.register_url_scheme(config::LINK_SCHEME).detach();

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx))),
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
