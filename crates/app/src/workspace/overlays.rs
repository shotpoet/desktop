//! 工作台上的全局浮层：分享弹窗与大图查看；各阶段经 `open_share`、`open_image` 打开，由 `WorkspaceView` 登记并承载

mod links;

use links::LinkOp;
use std::{rc::Rc, sync::Arc};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::library::ShareLink;

use crate::i18n::t;
use crate::images::Thumb;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::dialog::{leave_in, modal};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

/// 分享的对象：`asset` 为自己的生成结果或上传文件，由用户在弹窗里创建公开链接；否则直接分享 `url`
#[derive(Clone, Default)]
pub struct ShareTarget {
    pub asset: Option<String>,
    pub url: Option<String>,
    pub title: String,
    /// 弹窗预览与 Pinterest 使用的图片（站内路径）
    pub image: Option<String>,
    pub video: Option<String>,
    pub model: Option<String>,
    pub has_original: bool,
    pub ai_generated: bool,
    pub source: Option<Rc<crate::canvas::share_output::Source>>,
}

/// 打开分享弹窗的回调
type ShareOpener = Rc<dyn Fn(ShareTarget, &mut Window, &mut App)>;

/// 登记在全局的入口，工作台建立时设置
#[derive(Clone)]
pub struct Overlays {
    pub share: ShareOpener,
}

impl Global for Overlays {}

pub fn open_share(target: ShareTarget, window: &mut Window, cx: &mut App) {
    if let Some(overlays) = cx.try_global::<Overlays>().cloned() {
        (overlays.share)(target, window, cx);
    }
}

// 分享 -------------------------------------------------------------------------------------------------------------

struct Platform {
    name: &'static str,
    icon: &'static str,
}

const PLATFORMS: [Platform; 6] = [
    Platform { name: "X", icon: "social-x" },
    Platform { name: "Facebook", icon: "social-facebook" },
    Platform { name: "Reddit", icon: "social-reddit" },
    Platform { name: "Pinterest", icon: "social-pinterest" },
    Platform { name: "WhatsApp", icon: "social-whatsapp" },
    Platform { name: "Telegram", icon: "social-telegram" },
];

fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>().replace('+', "%20")
}

/// 各平台的分享地址：站内链接带上 `ref=share-<平台>`，Pinterest 需要图片地址
fn platform_href(platform: &str, link: &str, title: &str, image: Option<&str>) -> String {
    let tagged = match url::Url::parse(link) {
        Ok(mut parsed) => {
            parsed.query_pairs_mut().append_pair("ref", &format!("share-{}", platform.to_lowercase()));
            parsed.to_string()
        }
        Err(_) => link.to_owned(),
    };
    let (u, text) = (encode(&tagged), encode(title));

    match platform {
        "X" => format!("https://x.com/intent/post?url={u}&text={text}"),
        "Facebook" => format!("https://www.facebook.com/sharer/sharer.php?u={u}"),
        "Reddit" => format!("https://www.reddit.com/submit?url={u}&title={text}"),
        "Pinterest" => image
            .map(|image| format!("https://www.pinterest.com/pin/create/button/?url={u}&media={}&description={text}", encode(image)))
            .unwrap_or_default(),
        "WhatsApp" => {
            format!("https://wa.me/?text={}", encode(&if title.is_empty() { tagged.clone() } else { format!("{title} {tagged}") }))
        }
        _ => format!("https://t.me/share/url?url={u}&text={text}"),
    }
}

enum Link {
    Loading,
    /// 还没有公开链接
    None,
    Ready(ShareLink),
    Failed(&'static str),
}

pub struct ShareDialog {
    store: Entity<AppStore>,
    target: ShareTarget,
    client: Arc<shotpoet_core::api::Client>,
    link: Link,
    com: bool,
    download: bool,
    declared: bool,
    refresh: bool,
    suspended: bool,
    closed: bool,
    busy: bool,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for ShareDialog {}

impl ShareDialog {
    pub fn new(store: Entity<AppStore>, target: ShareTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |dialog, window, cx| dialog.on_activation(window.is_window_active(), cx)).detach();

        if let Some(image) = target.image.clone() {
            store.update(cx, |store, cx| store.prefetch_paths(vec![image], cx));
        }
        let mut this = Self {
            client: store.read(cx).client.clone(),
            store,
            target,
            link: Link::None,
            busy: false,
            refresh: false,
            suspended: false,
            closed: false,
            com: false,
            download: false,
            declared: false,
            focus,
        };
        this.request(LinkOp::Load, cx);
        this
    }

    fn url(&self) -> String {
        if self.suspended || self.refresh || self.busy {
            return String::new();
        }
        match (&self.target.asset, &self.link) {
            (Some(_), Link::Ready(link)) if !link.token.is_empty() => {
                let mut site = self.client.site().clone();
                site.set_path(&format!("/s/{}", link.token));
                site.to_string()
            }
            (None, _) => self.target.url.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn preference(&self, download: bool, window: &mut Window, cx: &Context<Self>) -> Div {
        let (id, label, selected) = if download {
            let value = if let Link::Ready(link) = &self.link { link.allow_download } else { self.download };
            ("share-download", t("share.allowDownload"), value)
        } else {
            let value = if let Link::Ready(link) = &self.link { link.ai_declared } else { self.declared };
            ("share-declare", t("share.declare"), value)
        };
        let dialog = cx.entity();
        div()
            .mt(px(16.))
            .h_flex()
            .items_center()
            .gap_3()
            .t_body()
            .when(self.busy || self.suspended || matches!(self.link, Link::Failed(_)), |row| row.opacity(0.48))
            .child(div().flex_1().child(label))
            .child(crate::ui::switch::switch(id, selected, window, cx, move |value, _, cx| {
                dialog.update(cx, |this, cx| this.toggle(download, value, cx));
            }))
    }
}

impl Render for ShareDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let url = self.url();
        let images = self.store.read(cx).images.clone();
        let has_media = self.target.image.is_some() || self.target.video.is_some();
        let asset = self.target.asset.is_some();
        let width = (f32::from(window.viewport_size().width) - 32.).min(440.);

        let height = (f32::from(window.viewport_size().height) - if self.com { 560. } else { 416. }).clamp(100., 240.);
        let preview = has_media.then(|| {
            let image = self.target.image.as_deref().and_then(|path| match images.get(path) {
                Some(Thumb::Ready(image)) => Some(image),
                _ => None,
            });

            let missing = image.is_none();
            div()
                .relative()
                .mt(px(24.))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(16.))
                .bg(p.background)
                .children(image.map(|image| img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Contain)))
                .when(missing, |frame| {
                    frame.children(
                        self.target
                            .source
                            .as_ref()
                            .and_then(|source| source.poster(cx))
                            .map(|poster| img(poster).size_full().object_fit(ObjectFit::Contain)),
                    )
                })
                .when(self.target.video.is_some(), |frame| {
                    frame.child(div().absolute().top(px(12.)).left(px(12.)).child(icon("play-circle", 20, p.on_image)))
                })
        });

        let titles = (has_media || asset).then(|| {
            div()
                .mt(px(if has_media { 16. } else { 24. }))
                .v_flex()
                .child(div().truncate().t_body_strong().child(self.target.title.clone()))
                .children(
                    self.target.model.clone().map(|model| div().mt(px(2.)).truncate().t_caption().text_color(p.tertiary).child(model)),
                )
        });

        let header = asset.then(|| {
            let revoke = matches!(self.link, Link::Ready(_)).then(|| {
                div()
                    .id("share-revoke")
                    .mr(px(-8.))
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(9.))
                    .t_caption()
                    .text_color(if self.busy { p.disabled } else { p.secondary })
                    .cursor_pointer()
                    .hover(|b| b.bg(p.surface_hover).text_color(p.primary))
                    .child(t("share.revoke"))
                    .on_click(cx.listener(|this, _, _, cx| this.request(LinkOp::Revoke, cx)))
            });

            div()
                .child(
                    div()
                        .mt(px(24.))
                        .h(px(20.))
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("globe", 16, p.secondary))
                        .child(div().flex_1().min_w_0().truncate().t_body_strong().child(t("share.publicLink")))
                        .children(revoke),
                )
                .child(div().mt(px(4.)).t_caption().text_color(p.tertiary).child(t("share.publicHint")))
        });

        let notice = (asset && self.com).then(|| {
            let row = if self.can_declare() {
                self.preference(false, window, cx)
            } else {
                div().mt(px(16.)).t_caption_strong().child(t(if self.target.model.is_some() { "share.generated" } else { "share.mixed" }))
            };
            let policy = self.client.site().join("/acceptable-use.html#ai-labels").ok();
            div().child(row).child(div().mt_2().t_caption().text_color(p.secondary).child(t("share.labelsHint"))).child(
                div().id("share-label-policy").t_caption().text_color(p.accent).cursor_pointer().child(t("share.policy")).on_click(
                    move |_, _, cx| {
                        if let Some(url) = &policy {
                            cx.open_url(url.as_str());
                        }
                    },
                ),
            )
        });
        let download = (asset && self.original()).then(|| self.preference(true, window, cx));

        let link_row: AnyElement = match (&self.link, asset) {
            (Link::None, true) => div()
                .id("share-create")
                .mt(px(16.))
                .h(px(48.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(14.))
                .bg(if self.busy { p.disabled } else { p.accent })
                .text_color(p.inverse)
                .t_body_strong()
                .cursor_pointer()
                .child(t(if self.busy { "share.creating" } else { "share.create" }))
                .on_click(cx.listener(|this, _, _, cx| this.create(cx)))
                .into_any_element(),
            (Link::Failed(message), true) => div()
                .mt(px(16.))
                .h(px(48.))
                .h_flex()
                .items_center()
                .gap_2()
                .t_body()
                .text_color(p.tertiary)
                .child(div().flex_1().child(t(message)))
                .child(
                    crate::ui::button::outline("share-retry", t("common.retry"))
                        .on_click(cx.listener(|this, _, _, cx| this.request(LinkOp::Load, cx))),
                )
                .into_any_element(),
            _ => {
                let copy_url = url.clone();
                let ready = !url.is_empty();

                div()
                    .mt(px(16.))
                    .h(px(48.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(12.))
                    .bg(p.background)
                    .pr(px(6.))
                    .pl(px(16.))
                    .child(div().flex_1().min_w_0().truncate().t_body().child(url.clone()))
                    .child(
                        div()
                            .id("share-copy")
                            .h(px(36.))
                            .px(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(12.))
                            .bg(if ready { p.accent } else { p.disabled })
                            .text_color(p.inverse)
                            .t_body_strong()
                            .when(ready, |button| button.cursor_pointer())
                            .child(t("share.copy"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if copy_url.is_empty() || !this.current(cx) || this.url() != copy_url {
                                    return;
                                }
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                                crate::ui::toast::show(cx, t("menu.linkCopied"), true);
                            })),
                    )
                    .into_any_element()
            }
        };

        let image_url = match &self.link {
            Link::Ready(link) if asset => link.image.clone(),
            _ if !asset => self.target.image.as_ref().and_then(|path| self.client.site().join(path).ok()).map(|url| url.to_string()),
            _ => None,
        };
        let platforms = div().mt(px(24.)).h_flex().justify_between().gap(px(8.)).children(PLATFORMS.iter().map(|platform| {
            let href =
                if url.is_empty() { String::new() } else { platform_href(platform.name, &url, &self.target.title, image_url.as_deref()) };
            let enabled = !href.is_empty();
            let link = url.clone();

            div()
                .id(SharedString::from(format!("share-{}", platform.name)))
                .size(px(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .when(enabled, |button| button.cursor_pointer().hover(|b| b.border_color(p.border_strong)))
                .tooltip(crate::ui::tooltip::text(platform.name))
                .child(icon(platform.icon, 20, if enabled { p.primary } else { p.disabled }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled && this.current(cx) && this.url() == link {
                        cx.open_url(&href);
                    }
                }))
        }));

        let panel = div()
            .id("share-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    leave_in(window, cx, |this, _, cx| this.close(cx));
                }
            }))
            .relative()
            .v_flex()
            .w(px(width))
            .max_h(window.viewport_size().height - px(32.))
            .overflow_y_scroll()
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .p(px(32.))
            .child(div().t_title().child(t("share.title")))
            .children(preview)
            .children(titles)
            .children(header)
            .children(notice)
            .children(download)
            .child(link_row)
            .when(self.com, |panel| panel.child(div().mt(px(16.)).t_caption().text_color(p.secondary).child(t("share.externalHint"))))
            .child(platforms)
            .child(
                div()
                    .id("share-close")
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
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
                    .on_click(cx.listener(|_, _, window, cx| leave_in(window, cx, |this, _, cx| this.close(cx)))),
            );

        let entity = cx.entity();

        modal(window, p, panel, move |window, cx| entity.update(cx, |_, cx| leave_in(window, cx, |this, _, cx| this.close(cx))))
            .into_any_element()
    }
}
