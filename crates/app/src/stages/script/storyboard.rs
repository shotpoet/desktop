//! 故事板页签：只读列出各集的段落，内容与下载的附录相同

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, Episode, Shot};

use super::export::reference_names;
use super::{Excerpt, PageScale};
use crate::i18n::t;
use crate::theme::{Palette, Typography};

/// 提示词里写成 `@[资产标识]` 的引用换成资产名称
pub fn prompt_text(text: &str, assets: &[Asset]) -> String {
    let mut out = String::new();
    let mut rest = text;

    while let Some(start) = rest.find("@[") {
        let tail = &rest[start + 2..];

        match tail.find(']') {
            Some(end) if !tail[..end].is_empty() && tail[..end].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) => {
                out.push_str(&rest[..start]);
                if let Some(asset) = assets.iter().find(|asset| asset.key == tail[..end]) {
                    out.push_str(&asset.name);
                }
                rest = &tail[end + 1..];
            }
            _ => {
                out.push_str(&rest[..start + 2]);
                rest = tail;
            }
        }
    }

    out.push_str(rest);

    out
}

/// `EP 01`
pub fn episode_tag(number: i64) -> String {
    format!("EP {number:02}")
}

/// `SEG 01`
pub fn segment_label(number: i64) -> String {
    format!("SEG {number:02}")
}

/// 段落的显示名：两位编号加名称，名称为空时只有编号
pub fn shot_label(shot: &Shot) -> String {
    let name = shot.name.trim();

    if name.is_empty() { format!("{:02}", shot.number) } else { format!("{:02} {name}", shot.number) }
}

/// `00:08`
pub fn duration_label(seconds: f64) -> String {
    let total = seconds.round() as i64;

    format!("{:02}:{:02}", total / 60, total % 60)
}

/// 按集号排列、有段落的集，段落按序号排列
pub fn sorted_storyboard<'a>(episodes: &'a [Episode], shots: &'a [Shot]) -> Vec<(&'a Episode, Vec<&'a Shot>)> {
    let mut list: Vec<&Episode> = episodes.iter().collect();
    list.sort_by_key(|episode| episode.number);

    list.into_iter()
        .map(|episode| {
            let mut segments: Vec<&Shot> = shots.iter().filter(|shot| shot.episode == episode.key).collect();
            segments.sort_by_key(|shot| shot.number);
            (episode, segments)
        })
        .filter(|(_, segments)| !segments.is_empty())
        .collect()
}

pub(super) fn view(episodes: &[Episode], shots: &[Shot], assets: &[Asset], scale: PageScale, excerpt: &mut Excerpt, p: Palette) -> Div {
    let list = sorted_storyboard(episodes, shots);
    let mut column = scale.page().v_flex().w_full().t_body().text_size(scale.px(14.)).line_height(scale.px(20.)).text_color(p.primary);
    let mut first = true;

    if list.is_empty() {
        return column.child(div().text_color(p.tertiary).child(t("agent.script.noStoryboard")));
    }

    for (episode, segments) in list {
        let title = if episode.title.is_empty() {
            episode_tag(episode.number)
        } else {
            format!("{} · {}", episode_tag(episode.number), episode.title)
        };

        excerpt.push(&title);
        column = column.child(
            div()
                .mt(scale.px(if first { 0. } else { 24. }))
                .text_size(scale.px(16.))
                .line_height(scale.px(24.))
                .font_weight(super::MEDIUM)
                .child(title),
        );
        first = false;

        for shot in segments {
            let prompt = prompt_text(&shot.prompt, assets).trim().to_owned();
            let references = reference_names(shot, assets);
            let label = shot_label(shot);
            excerpt.push(&label);
            excerpt.push(&prompt);

            column = column.child(
                div()
                    .mt(scale.px(16.))
                    .flex()
                    .items_baseline()
                    .gap(scale.px(8.))
                    .font_weight(super::MEDIUM)
                    .child(div().min_w_0().child(label))
                    .child(
                        scale
                            .caption()
                            .flex_none()
                            .text_color(p.tertiary)
                            .font_weight(FontWeight::NORMAL)
                            .child(duration_label(shot.seconds)),
                    ),
            );

            if !prompt.is_empty() {
                column = column.child(div().mt(scale.px(8.)).child(prompt));
            }

            if !references.is_empty() {
                column = column.child(
                    div()
                        .mt(scale.px(8.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(scale.px(6.))
                        .child(scale.caption().mr(scale.px(2.)).text_color(p.tertiary).child(t("agent.storyboard.referenceSubject")))
                        .children(references.into_iter().map(|name| {
                            scale
                                .caption()
                                .h(scale.px(24.))
                                .px(scale.px(10.))
                                .flex()
                                .items_center()
                                .rounded(scale.px(8.))
                                .bg(p.surface_hover)
                                .text_color(p.secondary)
                                .child(name)
                        })),
                );
            }
        }
    }

    column
}
