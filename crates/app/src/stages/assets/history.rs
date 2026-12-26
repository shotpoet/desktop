//! 版本历史：卡头的下拉列表，列出全部资产的版本，新的在前

use gpui_kit::*;
use shotpoet_core::agent::{Asset, Version};

use super::cover::ring_spinner;
use super::kit::{menu_item, popup};
use super::{AssetsStage, OpenRequest};
use crate::i18n::t_with;
use crate::images::Thumb;
use crate::store::{AppStore, assets::parse_millis};
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 版本的小缩略图：生成中与失败时为图标
pub fn version_thumb(store: &AppStore, p: Palette, version: &Version, size: f32, rounded: f32) -> Div {
    let frame = div()
        .relative()
        .size(px(size))
        .flex_none()
        .overflow_hidden()
        .rounded(px(rounded))
        .bg(p.surface_hover)
        .flex()
        .items_center()
        .justify_center();
    let media = store.media(version);

    if version.status == "pending" {
        return frame.child(ring_spinner(p, size * 0.5, 1.0));
    }

    if version.status == "failed" {
        return frame.child(icon("info", 12, p.warning));
    }

    let ready = (version.status == "ready" && !media.missing).then(|| media.image_key(320)).flatten().and_then(|key| {
        match store.images.get(&key) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        }
    });

    match ready {
        Some(image) => frame.child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover)),
        None => frame.child(icon("image-sparkle", 12, p.tertiary)),
    }
}

impl AssetsStage {
    /// 全部资产的版本，新的在前
    pub(super) fn history_view(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let source = self.store.read(cx);
        let Some(board) = source.board.as_ref() else { return div().into_any_element() };
        let mut entries: Vec<(&Asset, &Version)> =
            board.assets.iter().flat_map(|asset| asset.versions.iter().map(move |version| (asset, version))).collect();

        entries.sort_by_key(|(_, version)| std::cmp::Reverse(parse_millis(&version.created_at).unwrap_or(0)));

        let rows: Vec<AnyElement> = entries
            .into_iter()
            .map(|(asset, version)| {
                let key = asset.key.clone();
                let number = version.number;
                let this = this.clone();

                menu_item(SharedString::from(format!("history-{}", version.key)), p)
                    .child(version_thumb(source, p, version, 24., 4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(t_with("agent.assets.historyLine", &[("name", asset.name.clone()), ("number", number.to_string())])),
                    )
                    .child(
                        div()
                            .flex_none()
                            .t_caption()
                            .text_color(p.tertiary)
                            .child(crate::stages::version_time(&version.created_at).unwrap_or_default()),
                    )
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.history = false;
                            this.open_asset(OpenRequest { key: key.clone(), version: Some(number), edit: false }, window, cx);
                        })
                    })
                    .into_any_element()
            })
            .collect();

        deferred(
            div()
                .absolute()
                .top(px(44.))
                .right_0()
                .w(px(320.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                .child(popup(p).id("history-list").max_h(px(360.)).overflow_y_scroll().children(rows)),
        )
        .with_priority(5)
        .into_any_element()
    }
}
