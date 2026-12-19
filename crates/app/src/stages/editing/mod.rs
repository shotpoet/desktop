//! 剪辑阶段：剪辑方案的时间线与导出记录

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::Workspace as Board;
use shotpoet_editor::{Edit, Item, Track, TrackKind, layout_timeline};

use crate::stages::{Stage, card, empty};

pub mod preview;
mod preview_overlay;
use crate::store::{AppStore, edit_format};
use preview::PreviewView;

/// 时间轴的缩放：每秒占的像素
const PIXELS_PER_SECOND: f32 = 28.;

const ROW_HEIGHT: f32 = 34.;
const LABEL_WIDTH: f32 = 64.;

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;

    format!("{:02}:{:02}", total / 60, total % 60)
}

fn plan_name(board: &Board, edit: &Edit) -> String {
    if !edit.name.is_empty() {
        return edit.name.clone();
    }

    match board.episodes.iter().find(|episode| episode.key == edit.episode) {
        Some(episode) => format!("第 {} 集剪辑", episode.number),
        None => "合集剪辑".to_owned(),
    }
}

fn track_label(track: &Track) -> &'static str {
    match (track.kind, track.is_main()) {
        (_, true) => "主轨",
        (TrackKind::Video, _) => "视频",
        (TrackKind::Audio, _) => "音频",
        (TrackKind::Text, _) => "文字",
    }
}

fn item_label(board: &Board, item: &Item) -> String {
    if let Some(text) = &item.text {
        return text.clone();
    }

    if let Some(shot) = item.shot.as_deref().and_then(|key| board.shots.iter().find(|shot| shot.key == key)) {
        return if shot.name.is_empty() { format!("段落 {}", shot.number) } else { shot.name.clone() };
    }

    if item.upload.is_some() { "素材".to_owned() } else { "片段".to_owned() }
}

fn block_color(kind: TrackKind) -> Rgba {
    match kind {
        TrackKind::Video => rgb(0xcfdcea),
        TrackKind::Audio => rgb(0xd3e6d4),
        TrackKind::Text => rgb(0xf1e2bd),
    }
}

impl EditingStage {
    /// 剪辑阶段的卡片内容
    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let (board, sources) = {
            let store = self.store.read(cx);
            (store.board.clone(), store.sources.clone())
        };
        let Some(board) = board.as_ref() else { return div().into_any_element() };

        if board.edits.is_empty() {
            return div().flex_1().flex().items_center().justify_center().opacity(0.5).child("还没有剪辑方案").into_any_element();
        }

        let selected = self.edit.clone().filter(|key| board.edits.iter().any(|edit| &edit.key == key)).unwrap_or_else(|| board.edits[0].key.clone());
        let edit = board.edits.iter().find(|edit| edit.key == selected).expect("selected edit exists");

        let format = edit_format(board, &edit.episode);

        self.preview.update(cx, |preview, cx| preview.set_timeline(&edit.timeline, format.ratio, &format.resolution, cx));

        let plans = board.edits.iter().map(|plan| {
            let key = plan.key.clone();

            div()
                .id(SharedString::from(format!("edit-{}", plan.key)))
                .px_3()
                .py_1()
                .rounded(px(8.))
                .cursor_pointer()
                .border_1()
                .border_color(rgb(0xe4dfd3))
                .when(plan.key == selected, |chip| chip.bg(rgb(0xe8e4da)))
                .child(plan_name(board, plan))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit = Some(key.clone());
                    cx.notify();
                }))
        });

        let layout = layout_timeline(&edit.timeline, |item| {
            // 布局只需要时长；解析结果随调用释放，这里为每个片段缓存一份
            sources.get(&item.key)
        });
        let width = (layout.duration as f32 * PIXELS_PER_SECOND).max(480.) + 32.;

        let ruler = {
            let step = if layout.duration > 120.0 { 30 } else if layout.duration > 30.0 { 10 } else { 5 };
            let marks = (0..=(layout.duration as u64 + step)).step_by(step as usize);

            div().relative().h(px(22.)).w(px(width)).children(marks.map(|second| {
                div().absolute().left(px(second as f32 * PIXELS_PER_SECOND)).top_0().text_xs().opacity(0.55).child(clock(second as f64))
            }))
        };

        let tracks = edit.timeline.tracks.iter().enumerate().map(|(index, track)| {
            let blocks = track.items.iter().filter_map(|item| {
                let place = layout.placements.get(&item.key)?;
                let left = place.start as f32 * PIXELS_PER_SECOND;
                let block_width = (place.length as f32 * PIXELS_PER_SECOND).max(4.);

                Some(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(3.))
                        .h(px(ROW_HEIGHT - 6.))
                        .w(px(block_width))
                        .px_1()
                        .rounded(px(5.))
                        .bg(block_color(track.kind))
                        .overflow_hidden()
                        .text_xs()
                        .when(item.muted == Some(true), |block| block.opacity(0.55))
                        .child(item_label(board, item)),
                )
            });

            div()
                .id(SharedString::from(format!("track-{index}")))
                .h_flex()
                .h(px(ROW_HEIGHT))
                .when(track.hidden == Some(true), |row| row.opacity(0.4))
                .child(div().w(px(LABEL_WIDTH)).flex_none().text_xs().opacity(0.7).child(track_label(track)))
                .child(div().relative().h(px(ROW_HEIGHT)).w(px(width)).flex_none().rounded(px(6.)).bg(rgb(0xf6f3ec)).children(blocks))
        });

        let exports = board.exports.iter().filter(|export| export.edit.as_deref() == Some(edit.key.as_str())).map(|export| {
            let status = match export.status.as_str() {
                "done" => "已完成",
                "failed" => "失败",
                "running" => "导出中",
                _ => "等待中",
            };
            let detail = [export.resolution.clone(), export.fps.map(|fps| format!("{fps} fps"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");

            div()
                .h_flex()
                .justify_between()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(0xe4dfd3))
                .child(div().child(if export.name.is_empty() { format!("导出 {}", export.number) } else { export.name.clone() }))
                .child(div().text_sm().opacity(0.6).child(format!("{status} {detail}")))
        });

        div()
            .v_flex()
            .gap_4()
            .child(div().h_flex().flex_wrap().gap_2().children(plans))
            .child(div().h(px(380.)).flex_none().child(self.preview.clone()))
            .child(div().text_sm().opacity(0.6).child(format!("总时长 {}", clock(layout.duration))))
            .child(
                div()
                    .id("timeline")
                    .v_flex()
                    .gap_1()
                    .overflow_x_scroll()
                    .child(div().h_flex().child(div().w(px(LABEL_WIDTH)).flex_none()).child(ruler))
                    .children(tracks),
            )
            .child(div().v_flex().gap_2().child(div().text_sm().opacity(0.6).child("导出记录")).children(exports))
            .into_any_element()
    }
}

pub struct EditingStage {
    store: Entity<AppStore>,
    edit: Option<String>,
    preview: Entity<PreviewView>,
}

impl EditingStage {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let preview = cx.new(|cx| PreviewView::new(store.clone(), cx));

        Self { store, edit: None, preview }
    }
}

impl Render for EditingStage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.store.read(cx).board.is_some();
        let body = if loaded { self.body(cx) } else { empty(&crate::i18n::t("common.loading")) };

        card(Stage::Editing, crate::i18n::t(Stage::Editing.label_key()), body)
    }
}
