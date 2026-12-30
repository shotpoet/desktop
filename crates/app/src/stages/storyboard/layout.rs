//! 站位图的版本、首帧采用与图片预览

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Media, Shot};

use super::block::{BlockMenu, SegmentBlock};
use super::kit::{MenuRow, Preview, Tip, dropdown, modal_layer, popup_box, progress_ring};
use super::logic::{media_missing, shot_label};
use crate::i18n::{t, translate_server};
use crate::images::Thumb;
use crate::store::assets::thumb;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

struct FrameImage {
    source: Option<ImageSource>,
    failed: bool,
    generated: bool,
}

fn ai_label(p: Palette) -> Div {
    div()
        .flex_none()
        .rounded(px(8.))
        .px(px(6.))
        .py(px(2.))
        .bg(gpui_kit::rgba(0x000000cc))
        .t_caption_strong()
        .text_color(p.on_image)
        .child("AI 生成")
}

impl SegmentBlock {
    fn frame_image(&self, media: &Media, edge: u32, cx: &mut Context<Self>) -> Option<FrameImage> {
        let store = self.store.read(cx);
        let board = store.board.as_ref()?;
        let output = board.media_output(media)?;
        if media.status != "ready"
            || output.deleted_at.is_some()
            || store.assets.missing.contains(&output.id)
            || media_missing(board, media, &store.assets.paths)
        {
            return None;
        }
        let path = if store.assets.paths.contains_key(&output.id) {
            format!("local:{}", output.id)
        } else {
            thumb(output.image.as_deref().or(output.file.as_deref())?, edge)
        };
        let generated = matches!(store.client.site().host_str(), Some("shotpoet.com" | "www.shotpoet.com"))
            && (media.generation.as_deref().is_some_and(|key| !key.is_empty()) || output.ai_generated);
        let image = store.images.get(&path);
        if image.is_none() {
            self.store.update(cx, |store, cx| store.load_image(&path, cx));
        }
        let failed = matches!(image, Some(Thumb::Failed));
        let source = match image {
            Some(Thumb::Ready(image)) => Some(ImageSource::Image(image)),
            _ => None,
        };
        Some(FrameImage { source, failed, generated })
    }

    fn layout_versions(&self, versions: &[&Media], adopted: Option<&Media>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut menu = popup_box(p).id("layout-version-list").w(px(224.)).max_h(px(360.)).overflow_y_scroll();
        for media in versions {
            let photo = self.frame_image(media, 320, cx);
            let store = self.store.read(cx);
            let status = store
                .board
                .as_ref()
                .and_then(|board| self.version_status(board, media, &store.assets.paths))
                .or_else(|| photo.is_none().then(|| t("agent.storyboard.versionUnavailable")));
            let preview = div()
                .flex_none()
                .size(px(24.))
                .rounded(px(8.))
                .overflow_hidden()
                .bg(p.surface_hover)
                .flex()
                .items_center()
                .justify_center()
                .map(|el| match photo.and_then(|photo| photo.source) {
                    Some(image) => el.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                    None => el.child(icon("image-sparkle", 12, p.tertiary)),
                });
            let key = media.key.clone();
            let row = MenuRow::new(format!("layout-version-{key}"), format!("v{}", media.number))
                .leading(preview)
                .checked(adopted.is_some_and(|item| item.key == key))
                .disabled(status.is_some())
                .trail(status.map(SharedString::from))
                .on_select(self.action(cx, move |this, cx| {
                    this.close_menu(cx);
                    this.store.update(cx, |store, cx| store.adopt_media(&this.key, &key, cx));
                }));
            menu = menu.child(row.render(p));
        }
        dropdown(false, false, 24., self.action(cx, |this, cx| this.close_menu(cx)), menu).into_any_element()
    }

    pub(super) fn layout_frame(&self, shot: &Shot, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut versions: Vec<_> = shot.media.iter().filter(|media| media.kind == "image").collect();
        versions.sort_by_key(|media| media.number);
        let latest = *versions.last()?;
        let adopted = versions.iter().copied().rfind(|media| media.adopted && matches!(media.status.as_str(), "ready" | "missing"));
        let shown = adopted.or_else(|| versions.iter().copied().rfind(|media| media.status == "ready")).unwrap_or(latest);
        let photo = self.frame_image(shown, 320, cx);
        let store = self.store.read(cx);
        let writable = store.agent_available();
        let busy = store.storyboard.adopting.contains(&shot.key)
            || store.storyboard.launching.contains(&shot.key)
            || store.storyboard.uploading.contains(&shot.key);
        let key = shown.key.clone();
        let mut tile = div()
            .id("layout-frame")
            .relative()
            .size(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .overflow_hidden();
        if let Some(image) = photo.as_ref().and_then(|photo| photo.source.clone()) {
            let preview = key.clone();
            tile = tile.cursor_pointer().preview(image.clone(), p).child(img(image).size_full().object_fit(ObjectFit::Cover)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.close_menu(cx);
                    this.layout_preview = Some(preview.clone());
                    cx.notify();
                }),
            );
            if latest.status == "pending" {
                tile = tile.child(div().absolute().top(px(2.)).right(px(2.)).rounded_full().p(px(2.)).bg(p.surface).child(progress_ring(
                    "layout-next",
                    12.,
                    p.accent,
                )));
            }
        } else if shown.status == "pending" || photo.as_ref().is_some_and(|image| !image.failed) {
            tile = tile.child(progress_ring("layout-loading", 20., p.accent));
        } else if shown.status == "failed" {
            let reason = shown
                .error
                .as_deref()
                .filter(|error| !error.is_empty())
                .map(translate_server)
                .unwrap_or_else(|| t("agent.storyboard.failed"));
            tile = tile.tip(reason, p).child(icon("info", 16, p.warning));
        } else {
            let label = if photo.is_some() { "agent.storyboard.versionUnavailable" } else { "agent.storyboard.fileRemoved" };
            tile = tile.tip(t(label), p).child(icon("image-sparkle", 16, p.tertiary));
        }

        let compact = !self.prompt.enlarged && self.panel_width() < 420.;
        let first = adopted.is_some() && photo.is_some();
        let title = t("agent.storyboard.layoutFrame");
        let hint = if first { format!("{} · {}", title, t("agent.storyboard.firstFrame")) } else { title.clone() };
        let mut row = div()
            .h_flex()
            .h(px(40.))
            .flex_none()
            .items_center()
            .gap(px(4.))
            .pr(px(6.))
            .rounded(px(8.))
            .bg(p.surface_hover)
            .child(tile)
            .when(photo.as_ref().is_some_and(|image| image.generated), |el| el.child(ai_label(p)))
            .child(
                div()
                    .id("layout-label")
                    .v_flex()
                    .min_w_0()
                    .when(compact, |el| el.flex_1())
                    .when(!compact, |el| el.flex_none())
                    .px(px(4.))
                    .tip(hint, p)
                    .child(div().truncate().t_caption_strong().text_color(p.secondary).child(title))
                    .when(first, |el| {
                        el.child(div().truncate().t_caption().text_color(p.tertiary).child(t("agent.storyboard.firstFrame")))
                    }),
            );
        if writable && adopted.is_none() && photo.is_some() {
            row = row.child(
                div()
                    .id("layout-adopt")
                    .h(px(24.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .rounded_full()
                    .bg(p.accent)
                    .text_color(p.inverse)
                    .t_caption_strong()
                    .tip(t("agent.storyboard.adopt"), p)
                    .when(compact, |el| el.w(px(24.)).justify_center().child(icon("check", 16, p.inverse)))
                    .when(!compact, |el| el.px(px(8.)).child(t("agent.storyboard.adopt")))
                    .when(busy, |el| el.opacity(0.5))
                    .when(!busy, |el| {
                        el.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            this.store.update(cx, |store, cx| store.adopt_media(&this.key, &key, cx));
                        }))
                    }),
            );
        }
        if writable && versions.len() > 1 {
            let open = !busy && self.menu == Some(BlockMenu::LayoutVersions);
            row = row.child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        div()
                            .id("layout-versions")
                            .h(px(24.))
                            .h_flex()
                            .items_center()
                            .pl(px(6.))
                            .pr(px(2.))
                            .rounded_full()
                            .t_caption()
                            .tabular()
                            .text_color(if busy { p.disabled } else { p.secondary })
                            .child(div().max_w(px(40.)).truncate().child(format!("v{}", shown.number)))
                            .child(icon("chevron-down", 16, p.secondary))
                            .when(!open, |el| el.tip(format!("{} · v{}", t("agent.storyboard.layoutVersions"), shown.number), p))
                            .when(!busy, |el| {
                                el.cursor_pointer()
                                    .hover(|s| s.bg(p.surface_pressed))
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(BlockMenu::LayoutVersions, cx)))
                            }),
                    )
                    .when(open, |el| el.child(self.layout_versions(&versions, adopted, p, cx))),
            );
        }
        Some(row.into_any_element())
    }

    pub(super) fn layout_viewer(&mut self, shot: &Shot, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.layout_preview.as_deref()?;
        let Some(media) = shot.media.iter().find(|media| media.kind == "image" && media.key == key) else {
            self.layout_preview = None;
            return None;
        };
        let Some(photo) = self.frame_image(media, 2048, cx) else {
            self.layout_preview = None;
            return None;
        };
        let source = photo.source.or_else(|| self.frame_image(media, 320, cx)?.source);
        let p = cx.theme();
        let size = window.viewport_size();
        let close = self.action(cx, |this, cx| {
            this.layout_preview = None;
            cx.notify();
        });
        let header = div()
            .h_flex()
            .h(px(48.))
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .child(div().flex_1().min_w_0().truncate().t_body_strong().child(format!(
                "{} · {} v{}",
                shot_label(shot),
                t("agent.storyboard.layoutFrame"),
                media.number
            )))
            .when(photo.generated, |el| el.child(ai_label(p)))
            .child(
                div()
                    .id("layout-viewer-close")
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|el| el.bg(p.surface_hover))
                    .tip(t("common.close"), p)
                    .child(icon("close", 16, p.secondary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.layout_preview = None;
                        cx.notify();
                    })),
            );
        let picture = div().flex_1().min_h_0().w_full().flex().items_center().justify_center().map(|el| match source {
            Some(image) => el.child(img(image).size_full().object_fit(ObjectFit::Contain)),
            None if photo.failed => el.child(t("agent.storyboard.versionUnavailable")),
            None => el.child(progress_ring("layout-viewer-loading", 20., p.accent)),
        });
        let view = div()
            .v_flex()
            .w(size.width * 0.88)
            .h(size.height * 0.88)
            .rounded(px(16.))
            .overflow_hidden()
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(header)
            .child(picture);
        Some(div().id("layout-viewer").absolute().child(modal_layer(window, Some(p.overlay_image), close, view)).into_any_element())
    }
}
