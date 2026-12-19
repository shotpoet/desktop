//! 故事板阶段

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, Shot, Workspace};

use crate::images::Images;
use crate::stages::{Stage, card, empty, thumb};
use crate::store::AppStore;

fn shot_row(shot: &Shot, assets: &[Asset], cover: AnyElement) -> impl IntoElement {
    let names: Vec<&str> = shot.assets.iter().filter_map(|key| assets.iter().find(|asset| &asset.key == key).map(|asset| asset.name.as_str())).collect();
    let videos = shot.media.iter().filter(|media| media.kind == "video" && media.status == "ready").count();
    let title = if shot.name.is_empty() { format!("段落 {}", shot.number) } else { format!("{} · {}", shot.number, shot.name) };

    div()
        .h_flex()
        .gap_3()
        .p_3()
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(0xe4dfd3))
        .when(shot.status == "skipped", |row| row.opacity(0.5))
        .child(cover)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().child(title))
                .child(div().text_xs().opacity(0.6).child(format!("{} 秒 · 视频 {}", shot.seconds, videos)))
                .child(div().text_sm().opacity(0.75).child(shot.prompt.clone()))
                .when(!names.is_empty(), |row| row.child(div().text_xs().opacity(0.55).child(names.join(" · ")))),
        )
}

fn body(workspace: &Workspace, images: &Images) -> AnyElement {
    if workspace.shots.is_empty() {
        return empty("还没有故事板");
    }

    let sections = workspace.episodes.iter().filter_map(|episode| {
        let shots: Vec<&Shot> = workspace.shots.iter().filter(|shot| shot.episode == episode.key).collect();
        if shots.is_empty() {
            return None;
        }

        Some(
            div()
                .v_flex()
                .gap_2()
                .child(div().child(format!("第 {} 集 {}", episode.number, episode.title)))
                .children(shots.into_iter().map(|shot| shot_row(shot, &workspace.assets, thumb(images, workspace.shot_image(shot), px(144.), px(81.))))),
        )
    });

    div().v_flex().gap_5().children(sections).into_any_element()
}

pub struct StoryboardStage {
    store: Entity<AppStore>,
}

impl StoryboardStage {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store }
    }
}

impl Render for StoryboardStage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let body = match store.board.as_ref() {
            Some(board) => body(board, &store.images),
            None => empty(&crate::i18n::t("common.loading")),
        };

        card(Stage::Storyboard, crate::i18n::t(Stage::Storyboard.label_key()), body)
    }
}
