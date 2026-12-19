//! 大图：遮罩淡入，图片按原比例放进窗口，四周至少留 32；Esc 或点击遮罩关闭

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::AssetsStage;
use super::kit::{ring, shadow_dialog};
use crate::images::Thumb;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 要查看的图片：`preview` 是已读到的预览图缓存键，`file` 是原图缓存键；`label` 为名称与版本，`width`、`height` 为原图尺寸
#[derive(Clone)]
pub struct ViewedImage {
    pub preview: Option<String>,
    pub file: String,
    pub label: String,
    pub width: i64,
    pub height: i64,
}

impl AssetsStage {
    pub(super) fn viewer_view(&self, p: Palette, image: ViewedImage, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let viewport = window.viewport_size();
        let gap: f32 = if f32::from(viewport.width) < 640.0 { 16.0 } else { 32.0 };
        let aspect = if image.width > 0 && image.height > 0 { image.width as f32 / image.height as f32 } else { 1.0 };
        let edge = image.width.max(image.height) as f32;
        let mut width = (f32::from(viewport.width) - gap * 2.0).min((f32::from(viewport.height) - gap * 2.0) * aspect);

        if edge > 0.0 {
            width = width.min(edge * aspect.min(1.0));
        }

        let height = width / aspect;
        let source = self.store.read(cx);
        let sharp = match source.images.get(&image.file) {
            Some(Thumb::Ready(data)) => Some(data),
            _ => None,
        };
        let soft = image.preview.as_ref().and_then(|key| match source.images.get(key) {
            Some(Thumb::Ready(data)) => Some(data),
            _ => None,
        });
        let close = cx.listener(|this, _, _, cx| {
            this.viewer = None;
            cx.notify();
        });

        div()
            .id("viewer")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.viewer_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.viewer = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(div().id("viewer-backdrop").absolute().top_0().left_0().size_full().bg(p.overlay_image).occlude().on_click(close))
            .child(
                div()
                    .relative()
                    .w(px(width))
                    .h(px(height))
                    .overflow_hidden()
                    .rounded(px(20.))
                    .bg(p.surface)
                    .shadow(shadow_dialog(p))
                    .occlude()
                    .when_some(soft, |frame, data| {
                        frame.child(img(ImageSource::Image(data)).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover))
                    })
                    .when_some(sharp, |frame, data| {
                        frame.child(img(ImageSource::Image(data)).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover))
                    })
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .w_full()
                            .px_4()
                            .pt(px(40.))
                            .pb(px(12.))
                            .bg(linear_gradient(180., linear_color_stop(rgba(0x00000000), 0.), linear_color_stop(rgba(0x00000080), 1.)))
                            .t_body_strong()
                            .text_color(p.on_image)
                            .child(image.label.clone()),
                    )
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
                            .hover(|button| button.bg(p.surface_hover))
                            .child(icon("close", 20, p.primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.viewer = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[allow(dead_code)]
fn unused(p: Palette) -> Vec<BoxShadow> {
    ring(p)
}
