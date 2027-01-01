//! 三步进度条：圆点、两点之间的虚线与下方的步骤名

use std::f32::consts::TAU;
use std::rc::Rc;

use super::progress::{Stage, Track};
use super::*;
use crate::ui::motion::{cubic_out, element_tween};

/// 每步的宽度与相邻两步圆心的距离
const CELL: f32 = 80.;
const PITCH: f32 = 96.;
pub(in crate::canvas) const WIDTH: f32 = CELL + PITCH * 2.;
/// 虚线两端相对前一个圆心的位置
const DASH: (f32, f32) = (21., 75.);
/// 圆点外进度环的半径
const RING: f32 = 15.5;

pub(in crate::canvas) const LABELS: [&str; 3] =
    ["desktop.canvas.board.step.shots", "desktop.canvas.board.step.assets", "desktop.canvas.board.step.prompts"];

fn colors(stage: Stage, p: Palette) -> (Rgba, Rgba) {
    match stage {
        Stage::Done => (p.primary, p.inverse),
        Stage::Current => (p.accent, p.on_image),
        Stage::Todo => (p.background, p.secondary),
        Stage::Missing => (p.warning.opacity(0.15), p.warning),
    }
}

/// 从顶部顺时针画出 `fraction` 圈
fn ring(size: f32, fraction: f32, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let fraction = fraction.clamp(0., 0.999);
            if fraction <= 0. {
                return;
            }
            let at = |turn: f32| {
                let angle = (turn - 0.25) * TAU;
                center + point(px(RING * angle.cos()), px(RING * angle.sin()))
            };
            let mut path = PathBuilder::stroke(px(1.));
            path.move_to(at(0.));
            path.arc_to(point(px(RING), px(RING)), px(0.), fraction > 0.5, true, at(fraction));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .left(px(-4.))
    .top(px(-4.))
    .size(px(size + 8.))
}

fn dashes(size: f32, track: Track, fine: bool, p: Palette) -> impl IntoElement {
    let color = |index: usize| match (track.stages[index], track.stages[index + 1]) {
        (_, Stage::Missing) => p.warning,
        (Stage::Done, _) if fine => p.secondary,
        (Stage::Done, _) => p.primary,
        _ => p.border,
    };
    let colors = [color(0), color(1)];
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (index, color) in colors.into_iter().enumerate() {
                let start = CELL / 2. + PITCH * index as f32;
                let mut line = PathBuilder::stroke(px(1.)).dash_array(&if fine { [px(1.5), px(2.5)] } else { [px(3.), px(2.5)] });
                line.move_to(bounds.origin + point(px(start + DASH.0), px(size / 2. + 0.25)));
                line.line_to(bounds.origin + point(px(start + DASH.1), px(size / 2. + 0.25)));
                if let Ok(path) = line.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .w(px(WIDTH))
    .h(px(size))
}

fn dot(index: usize, stage: Stage, size: f32, p: Palette) -> Div {
    let (fill, text) = colors(stage, p);
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(fill)
        .text_color(text)
        .t_body()
        .map(|d| match stage {
            Stage::Done => d.child(icon("check", 16, text)),
            Stage::Missing => d.child(icon("info", 16, text)),
            _ => d.child((index + 1).to_string()),
        })
}

/// 节点卡面上的步骤，圆 26
pub(in crate::canvas) fn card(track: Track, p: Palette) -> Div {
    div().relative().flex_none().w(px(WIDTH)).h_flex().child(dashes(26., track, true, p)).children(
        track.stages.into_iter().enumerate().map(|(index, stage)| {
            div()
                .flex_none()
                .w(px(CELL))
                .when(index > 0, |d| d.ml(px(PITCH - CELL)))
                .v_flex()
                .items_center()
                .gap(px(8.))
                .child(dot(index, stage, 26., p))
                .child(div().whitespace_nowrap().t_caption_strong().text_color(p.secondary).child(t(LABELS[index])))
        }),
    )
}

/// 弹窗顶部的步骤，圆 24，圆外是这一步完成的比例。点击步骤直接跳转
pub(super) fn header(
    track: Track,
    at: usize,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
    go: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let go = Rc::new(go);
    let mut row = div().relative().flex_none().w(px(WIDTH)).h_flex().child(dashes(24., track, false, p));
    for (index, stage) in track.stages.into_iter().enumerate() {
        let ringed = index > 0 && matches!(stage, Stage::Current | Stage::Missing);
        let sweep = element_tween(window, cx, ("story-ring", index), if ringed { track.ratios[index] } else { 0. }, 520, cubic_out);
        let (fill, text) = colors(stage, p);
        let go = go.clone();
        row = row.child(
            div()
                .id(("story-step", index))
                .flex_none()
                .w(px(CELL))
                .when(index > 0, |d| d.ml(px(PITCH - CELL)))
                .v_flex()
                .items_center()
                .gap(px(8.))
                .when(index != at, |d| d.cursor_pointer().on_click(move |_, window, cx| go(index, window, cx)))
                .child(
                    dot(index, stage, 24., p)
                        .when(ringed, |d| d.child(ring(24., sweep, if stage == Stage::Missing { text } else { fill }))),
                )
                .child(div().whitespace_nowrap().t_body_strong().text_color(p.primary).child(t(LABELS[index]))),
        );
    }
    row
}
