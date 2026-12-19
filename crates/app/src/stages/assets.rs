//! 资产阶段

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, Workspace};

use crate::images::Images;
use crate::stages::{Stage, card, empty, thumb};
use crate::store::AppStore;

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "character" => "角色",
        "scene" => "场景",
        "prop" => "道具",
        _ => "其他",
    }
}

fn asset_tile(asset: &Asset, image: AnyElement) -> impl IntoElement {
    div()
        .v_flex()
        .gap_1()
        .w(px(240.))
        .p_3()
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(0xe4dfd3))
        .child(image)
        .child(div().child(asset.name.clone()))
        .child(div().text_sm().opacity(0.7).line_clamp(4).child(asset.description.clone()))
        .when(!asset.tags.is_empty(), |tile| tile.child(div().text_xs().opacity(0.55).child(asset.tags.join(" · "))))
}

fn body(workspace: &Workspace, images: &Images) -> AnyElement {
    if workspace.assets.is_empty() {
        return empty("还没有资产");
    }

    let groups = ["character", "scene", "prop"].into_iter().filter_map(|kind| {
        let items: Vec<&Asset> = workspace.assets.iter().filter(|asset| asset.kind == kind).collect();
        if items.is_empty() {
            return None;
        }

        Some(
            div()
                .v_flex()
                .gap_2()
                .child(div().opacity(0.6).text_sm().child(format!("{} · {}", kind_label(kind), items.len())))
                .child(div().h_flex().flex_wrap().gap_3().children(items.into_iter().map(|asset| asset_tile(asset, thumb(images, workspace.asset_image(asset), px(216.), px(144.)))))),
        )
    });

    div().v_flex().gap_5().children(groups).into_any_element()
}


pub struct AssetsStage {
    store: Entity<AppStore>,
}

impl AssetsStage {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store }
    }
}

impl Render for AssetsStage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let body = match store.board.as_ref() {
            Some(board) => body(board, &store.images),
            None => empty(&crate::i18n::t("common.loading")),
        };

        card(Stage::Assets, crate::i18n::t(Stage::Assets.label_key()), body)
    }
}
