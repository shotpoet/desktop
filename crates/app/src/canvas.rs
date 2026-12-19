//! 工作台画布：阶段页签与剧本、资产、故事板卡片

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, Episode, Shot, Workspace};

use crate::images::{Images, Thumb};

/// 画布的阶段
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Script,
    Assets,
    Storyboard,
    Editing,
}

impl Stage {
    pub const ALL: [Stage; 4] = [Stage::Script, Stage::Assets, Stage::Storyboard, Stage::Editing];

    pub fn label(self) -> &'static str {
        match self {
            Stage::Script => "剧本",
            Stage::Assets => "资产",
            Stage::Storyboard => "故事板",
            Stage::Editing => "剪辑",
        }
    }

    /// 卡片宽度：剧本 640，其余 1080
    fn width(self) -> f32 {
        match self {
            Stage::Script => 640.,
            _ => 1080.,
        }
    }
}

fn card(stage: Stage, title: &str, body: impl IntoElement) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .max_w(px(stage.width()))
        .h_full()
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(0xe4dfd3))
        .bg(rgb(0xffffff))
        .child(div().px_4().py_3().border_b_1().border_color(rgb(0xe4dfd3)).text_lg().child(title.to_owned()))
        .child(div().id(SharedString::from(format!("card-{}", stage.label()))).v_flex().flex_1().gap_4().p_4().overflow_y_scroll().child(body))
}

/// 预览图：读到前与读取失败时显示底色
fn thumb(images: &Images, path: Option<&str>, width: Pixels, height: Pixels) -> AnyElement {
    let frame = div().w(width).h(height).flex_none().rounded(px(8.)).overflow_hidden().bg(rgb(0xf1eee7));

    match path.and_then(|path| images.get(path)) {
        Some(Thumb::Ready(image)) => frame.child(img(ImageSource::Image(image)).w(width).h(height).object_fit(ObjectFit::Cover)).into_any_element(),
        _ => frame.into_any_element(),
    }
}

fn empty(text: &str) -> AnyElement {
    div().flex_1().flex().items_center().justify_center().opacity(0.5).child(text.to_owned()).into_any_element()
}

fn script(workspace: &Workspace) -> AnyElement {
    let body = workspace.script.as_ref().map(|script| script.body.trim().to_owned()).unwrap_or_default();
    let worldview = workspace.script.as_ref().map(|script| script.worldview.trim().to_owned()).unwrap_or_default();

    if body.is_empty() && worldview.is_empty() && workspace.episodes.is_empty() {
        return empty("还没有剧本");
    }

    let episodes = workspace.episodes.iter().map(|episode: &Episode| {
        div()
            .v_flex()
            .gap_1()
            .child(div().child(format!("第 {} 集 {}", episode.number, episode.title)))
            .child(div().text_sm().opacity(0.7).child(episode.synopsis.clone()))
    });

    div()
        .v_flex()
        .gap_4()
        .when(!body.is_empty(), |column| column.child(TextView::markdown("script-body", body.clone())))
        .when(!workspace.episodes.is_empty(), |column| column.child(div().v_flex().gap_3().child(div().opacity(0.6).text_sm().child("分集")).children(episodes)))
        .when(!worldview.is_empty(), |column| column.child(div().v_flex().gap_2().child(div().opacity(0.6).text_sm().child("世界观")).child(TextView::markdown("script-worldview", worldview.clone()))))
        .into_any_element()
}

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

fn assets(workspace: &Workspace, images: &Images) -> AnyElement {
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

fn storyboard(workspace: &Workspace, images: &Images) -> AnyElement {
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

/// 阶段卡片
pub fn stage_card(stage: Stage, workspace: Option<&Workspace>, images: &Images) -> AnyElement {
    let Some(workspace) = workspace else {
        return card(stage, stage.label(), empty("正在读取项目")).into_any_element();
    };

    let body = match stage {
        Stage::Script => script(workspace),
        Stage::Assets => assets(workspace, images),
        Stage::Storyboard => storyboard(workspace, images),
        Stage::Editing => empty(""),
    };

    card(stage, stage.label(), body).into_any_element()
}

/// 带标题栏的阶段卡片，内容由调用方给出
pub fn framed(stage: Stage, body: AnyElement) -> AnyElement {
    card(stage, stage.label(), body).into_any_element()
}
