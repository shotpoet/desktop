//! 工作台上的全局浮层：分享弹窗与大图查看；各阶段经 `open_share`、`open_image` 打开，由 `WorkspaceView` 登记并承载

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::library::ShareLink;

use crate::i18n::t;
use crate::images::Thumb;
use crate::pages::widgets::overlay;
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::dialog::modal;
use crate::ui::icon;

/// 分享的对象：`asset` 为自己的生成结果或上传文件，由用户在弹窗里创建公开链接；否则直接分享 `url`
#[derive(Clone, Debug, Default)]
pub struct ShareTarget {
    pub asset: Option<String>,
    pub url: Option<String>,
    pub title: String,
    /// 弹窗预览与 Pinterest 使用的图片（站内路径）
    pub image: Option<String>,
    pub video: Option<String>,
    pub model: Option<String>,
}

/// 大图：`src` 为站内路径，`label` 为引用名称，`name` 为文件名；`on_edit` 给出时右下角为「剪辑」入口
#[derive(Clone)]
pub struct ViewedImage {
    pub src: String,
    pub label: String,
    pub name: Option<String>,
    pub on_edit: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
}

/// 登记在全局的入口，工作台建立时设置
#[derive(Clone)]
pub struct Overlays {
    pub share: Rc<dyn Fn(ShareTarget, &mut Window, &mut App)>,
    pub image: Rc<dyn Fn(Vec<ViewedImage>, usize, &mut Window, &mut App)>,
}

impl Global for Overlays {}

pub fn open_share(target: ShareTarget, window: &mut Window, cx: &mut App) {
    if let Some(overlays) = cx.try_global::<Overlays>().cloned() {
        (overlays.share)(target, window, cx);
    }
}

/// 打开大图：给出一组时先显示第 `index` 张，可在组内左右切换
pub fn open_image(images: Vec<ViewedImage>, index: usize, window: &mut Window, cx: &mut App) {
    if let Some(overlays) = cx.try_global::<Overlays>().cloned() {
        (overlays.image)(images, index, window, cx);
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
    Failed,
}

pub struct ShareDialog {
    store: Entity<AppStore>,
    target: ShareTarget,
    link: Link,
    busy: bool,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for ShareDialog {}

impl ShareDialog {
    pub fn new(store: Entity<AppStore>, target: ShareTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        if let Some(image) = target.image.clone() {
            store.update(cx, |store, cx| store.prefetch_paths(vec![image], cx));
        }

        let mut this = Self { store, link: if target.asset.is_some() { Link::Loading } else { Link::None }, target, busy: false, focus };

        if let Some(asset) = this.target.asset.clone() {
            let client = this.store.read(cx).client.clone();

            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move { client.share_link(&asset).await }).await;
                let _ = this.update(cx, |this, cx| {
                    this.link = match result {
                        Ok(Ok(Some(link))) => Link::Ready(link),
                        Ok(Ok(None)) => Link::None,
                        _ => Link::Failed,
                    };
                    cx.notify();
                });
            })
            .detach();
        }

        this.busy = false;
        this
    }

    fn url(&self, cx: &App) -> String {
        match (&self.target.asset, &self.link) {
            (Some(_), Link::Ready(link)) => {
                let mut site = shotpoet_core::config::site();
                site.set_path(&format!("/s/{}", link.token));
                let _ = cx;
                site.to_string()
            }
            (None, _) => self.target.url.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(asset) = self.target.asset.clone() else { return };
        let client = self.store.read(cx).client.clone();
        self.busy = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_share(&asset, None).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(Some(link))) => this.link = Link::Ready(link),
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        let text = crate::store::start::error_text(&error, "share.failed");
                        crate::ui::toast::error(cx, text);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke(&mut self, cx: &mut Context<Self>) {
        let Some(asset) = self.target.asset.clone() else { return };
        let client = self.store.read(cx).client.clone();
        self.busy = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.revoke_share(&asset).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => {
                        this.link = Link::None;
                        crate::ui::toast::show(cx, t("share.revoked"), true);
                    }
                    Ok(Err(error)) => {
                        let text = crate::store::start::error_text(&error, "share.failed");
                        crate::ui::toast::error(cx, text);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ShareDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let url = self.url(cx);
        let images = self.store.read(cx).images.clone();
        let has_media = self.target.image.is_some() || self.target.video.is_some();
        let asset = self.target.asset.is_some();
        let width = (f32::from(window.viewport_size().width) - 32.).min(440.);

        let preview = has_media.then(|| {
            let image = self.target.image.as_deref().and_then(|path| match images.get(path) {
                Some(Thumb::Ready(image)) => Some(image),
                _ => None,
            });

            div()
                .relative()
                .mt(px(24.))
                .h(px(240.))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(16.))
                .bg(p.background)
                .children(image.map(|image| img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Contain)))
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
                    .rounded_full()
                    .t_caption()
                    .text_color(if self.busy { p.disabled } else { p.secondary })
                    .cursor_pointer()
                    .hover(|b| b.bg(p.surface_hover).text_color(p.primary))
                    .child(t("share.revoke"))
                    .on_click(cx.listener(|this, _, _, cx| this.revoke(cx)))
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

        let link_row: AnyElement = match (&self.link, asset) {
            (Link::None, true) => div()
                .id("share-create")
                .mt(px(16.))
                .h(px(48.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(if self.busy { p.disabled } else { p.accent })
                .text_color(p.inverse)
                .t_body_strong()
                .cursor_pointer()
                .child(t(if self.busy { "share.creating" } else { "share.create" }))
                .on_click(cx.listener(|this, _, _, cx| this.create(cx)))
                .into_any_element(),
            (Link::Failed, true) => div()
                .mt(px(16.))
                .h(px(48.))
                .flex()
                .items_center()
                .t_body()
                .text_color(p.tertiary)
                .child(t("share.loadFailed"))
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
                            .rounded_full()
                            .bg(if ready { p.accent } else { p.disabled })
                            .text_color(p.inverse)
                            .t_body_strong()
                            .when(ready, |button| button.cursor_pointer())
                            .child(t("share.copy"))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                if copy_url.is_empty() {
                                    return;
                                }
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                                crate::ui::toast::show(cx, t("menu.linkCopied"), true);
                            })),
                    )
                    .into_any_element()
            }
        };

        let image_url = self.target.image.as_ref().map(|path| {
            let mut site = shotpoet_core::config::site();
            site.set_path(path);
            site.to_string()
        });
        let platforms = div().mt(px(24.)).h_flex().justify_between().gap(px(8.)).children(PLATFORMS.iter().map(|platform| {
            let href =
                if url.is_empty() { String::new() } else { platform_href(platform.name, &url, &self.target.title, image_url.as_deref()) };
            let enabled = !href.is_empty();

            div()
                .id(SharedString::from(format!("share-{}", platform.name)))
                .size(px(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .when(enabled, |button| button.cursor_pointer().hover(|b| b.border_color(p.border_strong)))
                .tooltip(crate::ui::tooltip::text(platform.name))
                .child(icon(platform.icon, 20, if enabled { p.primary } else { p.disabled }))
                .on_click(move |_, _, cx| {
                    if enabled {
                        cx.open_url(&href);
                    }
                })
        }));

        let panel = div()
            .id("share-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(DismissEvent);
                }
            }))
            .relative()
            .v_flex()
            .w(px(width))
            .max_h(window.viewport_size().height - px(32.))
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .p(px(32.))
            .child(div().t_title().child(t("share.title")))
            .children(preview)
            .children(titles)
            .children(header)
            .child(link_row)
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
                    .rounded_full()
                    .bg(p.surface)
                    .shadow(p.popover())
                    .cursor_pointer()
                    .hover(|b| b.bg(p.surface_hover))
                    .child(icon("close", 20, p.primary))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            );

        let entity = cx.entity();

        modal(window, p, panel, move |_, cx| entity.update(cx, |_, cx| cx.emit(DismissEvent))).into_any_element()
    }
}

// 大图 -------------------------------------------------------------------------------------------------------------

pub struct ImageViewer {
    store: Entity<AppStore>,
    images: Vec<ViewedImage>,
    index: usize,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for ImageViewer {}

impl ImageViewer {
    pub fn new(store: Entity<AppStore>, images: Vec<ViewedImage>, index: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let paths = images.iter().map(|image| image.src.clone()).collect();
        store.update(cx, |store, cx| store.prefetch_paths(paths, cx));

        Self { store, index: index.min(images.len().saturating_sub(1)), images, focus }
    }

    fn go(&mut self, next: isize, cx: &mut Context<Self>) {
        if next >= 0 && (next as usize) < self.images.len() && next as usize != self.index {
            self.index = next as usize;
            cx.notify();
        }
    }

    fn arrow(&self, id: &'static str, left: bool, visible: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(id)
            .absolute()
            .top_1_2()
            .mt(px(-18.))
            .when(left, |a| a.left(px(24.)))
            .when(!left, |a| a.right(px(24.)))
            .size(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(p.surface)
            .shadow(p.popover())
            .cursor_pointer()
            .hover(|b| b.bg(p.surface_hover))
            .when(!visible, |a| a.invisible())
            .child(icon(if left { "chevron-left" } else { "chevron-right" }, 20, p.primary))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.go(this.index as isize + if left { -1 } else { 1 }, cx);
            }))
    }
}

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let Some(current) = self.images.get(self.index).cloned() else { return div().into_any_element() };
        let images = self.store.read(cx).images.clone();
        let gallery = self.images.len() > 1;
        let gap_x = if gallery { 80. } else { 32. };
        let viewport = window.viewport_size();
        let (max_w, max_h) = (f32::from(viewport.width) - gap_x * 2., f32::from(viewport.height) - 64.);

        let picture = match images.get(&current.src) {
            Some(Thumb::Ready(image)) => {
                img(ImageSource::Image(image)).max_w(px(max_w)).max_h(px(max_h)).object_fit(ObjectFit::Contain).into_any_element()
            }
            _ => div().size(px(120.)).into_any_element(),
        };
        let edit = current.on_edit.clone();

        let frame = div()
            .id("viewer-frame")
            .relative()
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(picture)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h_flex()
                    .items_baseline()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(40.))
                    .pb(px(if edit.is_some() { 20. } else { 12. }))
                    .pr(px(if edit.is_some() { 128. } else { 16. }))
                    .bg(linear_gradient(180., linear_color_stop(rgba(0x00000000), 0.), linear_color_stop(rgba(0x00000080), 1.)))
                    .text_color(p.on_image)
                    .child(div().flex_none().t_body_strong().child(current.label.clone()))
                    .children(current.name.clone().map(|name| div().min_w_0().truncate().t_caption().child(name))),
            )
            .children(edit.map(|edit| {
                div()
                    .id("viewer-edit")
                    .absolute()
                    .right(px(12.))
                    .bottom(px(12.))
                    .h(px(36.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(12.))
                    .pl(px(8.))
                    .rounded_full()
                    .bg(p.surface)
                    .text_color(p.primary)
                    .shadow(p.popover())
                    .t_body()
                    .cursor_pointer()
                    .hover(|b| b.bg(p.surface_hover))
                    .child(icon("editing", 20, p.primary))
                    .child(t("common.editing"))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.emit(DismissEvent);
                        edit(window, cx);
                    }))
            }))
            .child(
                div()
                    .id("viewer-close")
                    .absolute()
                    .top(px(12.))
                    .right(px(12.))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(p.surface)
                    .shadow(p.popover())
                    .cursor_pointer()
                    .hover(|b| b.bg(p.surface_hover))
                    .child(icon("close", 20, p.primary))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
            );

        let (previous, next) = (self.index > 0, self.index + 1 < self.images.len());

        overlay(
            window,
            div()
                .id("viewer")
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        cx.emit(DismissEvent);
                    }
                    "left" => this.go(this.index as isize - 1, cx),
                    "right" => this.go(this.index as isize + 1, cx),
                    _ => {}
                }))
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(p.overlay_image)
                .occlude()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
                .child(frame)
                .when(gallery, |root| {
                    root.child(self.arrow("viewer-prev", true, previous, p, cx)).child(self.arrow("viewer-next", false, next, p, cx))
                }),
        )
        .into_any_element()
    }
}
