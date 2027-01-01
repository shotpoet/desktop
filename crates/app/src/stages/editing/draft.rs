//! 草稿参数：没有选中片段时，右侧面板显示的方案名称、所属项目、时长与画面规格

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{Layout, Timeline};
use shotpoet_exporter::{Resolution, frame_size};

use super::widgets::Tip as _;
use super::{CutRename, EditingStage, RATIOS};
use crate::i18n::{t, t_with};
use crate::store::editing::{FPS, edit_id};
use crate::theme::{Palette, Typography};

/// `00:00:22:00`：时、分、秒与帧
pub(super) fn timecode(seconds: f64) -> String {
    let frames = (seconds.max(0.0) * FPS).round() as u64;
    let fps = FPS as u64;
    let whole = frames / fps;

    format!("{:02}:{:02}:{:02}:{:02}", whole / 3600, whole / 60 % 60, whole % 60, frames % fps)
}

impl EditingStage {
    /// 成片的宽高
    pub(super) fn frame_size(&self, cx: &App) -> Option<(u32, u32)> {
        let store = self.store.read(cx);
        let format = store.cut_format(store.board.as_ref()?, &store.editing_scope(), &store.current_timeline());

        Some(frame_size(format.ratio, Resolution::parse(&format.resolution).unwrap_or(Resolution::P1080)))
    }

    /// 当前方案在列表中的名称：`时间线 01`
    pub(super) fn timeline_label(&self, cx: &App) -> String {
        let store = self.store.read(cx);
        let current = store.current_edit_ref().map(edit_id);
        let index = store.scope_edits().iter().position(|edit| Some(edit_id(edit)) == current).unwrap_or(0);

        t_with("desktop.cut.timeline", &[("number", format!("{:02}", index + 1))])
    }

    pub(super) fn render_draft(&mut self, p: Palette, timeline: &Timeline, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let name = store.current_edit_ref().map(|edit| edit.name.clone()).unwrap_or_default();
        let project = store.board.as_ref().map(|board| board.project.name.clone()).unwrap_or_default();
        let canvas = store.canvas_board.is_some();
        let format = store.board.as_ref().map(|board| store.cut_format(board, &store.editing_scope(), timeline));
        let ratio = format.map(|format| format.ratio_label).unwrap_or_default();
        let size = self.frame_size(cx).map(|(width, height)| format!("{width} × {height}")).unwrap_or_default();
        let drafting = self.drafting;
        let row = |id: &'static str, label: String, content: AnyElement| {
            div()
                .id(id)
                .h_flex()
                .h(px(32.))
                .items_center()
                .child(div().w(px(104.)).pr(px(8.)).flex_none().t_caption().text_color(p.secondary).child(div().truncate().child(label)))
                .child(div().flex_1().min_w_0().child(content))
        };
        let plain = |id: &'static str, label: &str, value: String| {
            let text = div()
                .id(SharedString::from(format!("{id}-value")))
                .truncate()
                .t_caption_strong()
                .text_color(p.primary)
                .child(value.clone())
                .when(value.chars().count() > 12, |text| text.tip(value));

            row(id, t(&format!("desktop.cut.draft.{label}")), text.into_any_element())
        };

        let title = if drafting {
            let input = div()
                .h(px(32.))
                .h_flex()
                .items_center()
                .rounded(px(8.))
                .bg(p.background)
                .t_caption()
                .child(Input::new(&self.name_input).appearance(false).bordered(false).focus_bordered(false).w_full());

            row("draft-name", t("desktop.cut.draft.name"), input.into_any_element())
        } else {
            plain("draft-name", "name", name)
        };
        let aspect = if drafting && canvas {
            let select = self.ratio_field("draft-ratio", timeline, ratio, true, p, cx);

            row("draft-ratio-row", t("desktop.cut.draft.ratio"), select)
        } else {
            plain("draft-ratio-row", "ratio", ratio)
        };

        div()
            .v_flex()
            .size_full()
            .child(
                div()
                    .h_flex()
                    .h(px(48.))
                    .flex_none()
                    .px(px(15.))
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .t_body_strong()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.primary)
                    .child(t("desktop.cut.draft.title")),
            )
            .child(
                div()
                    .id("draft-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .v_flex()
                            .px(px(15.))
                            .pt(px(10.))
                            .pb(px(8.))
                            .child(title)
                            .child(plain("draft-project", "project", project))
                            .child(plain("draft-timeline", "timeline", self.timeline_label(cx)))
                            .child(plain("draft-length", "length", timecode(layout.duration))),
                    )
                    .child(
                        div()
                            .v_flex()
                            .px(px(15.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(p.border)
                            .child(aspect)
                            .child(plain("draft-size", "size", size))
                            .child(plain("draft-fps", "fps", t_with("desktop.cut.draft.frames", &[("count", format!("{}", FPS as u64))])))
                            .child(plain("draft-color", "color", "Rec.709 SDR".to_owned()))
                            .child(plain("draft-sample", "sample", "48 kHz".to_owned())),
                    ),
            )
            .child(
                div().h_flex().h(px(57.)).flex_none().px(px(11.)).items_center().justify_end().border_t_1().border_color(p.border).child(
                    div()
                        .id("draft-edit")
                        .h(px(32.))
                        .min_w(px(76.))
                        .px(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .bg(p.background)
                        .t_body_strong()
                        .text_color(p.primary)
                        .cursor_pointer()
                        .hover(move |style| style.bg(p.surface_hover))
                        .active(move |style| style.bg(p.surface_pressed))
                        .child(t(if drafting { "desktop.cut.draft.done" } else { "desktop.cut.draft.edit" }))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_draft(window, cx))),
                ),
            )
            .into_any_element()
    }

    /// 进入或结束草稿参数的修改
    fn toggle_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drafting = !self.drafting;

        if !self.drafting {
            self.finish_rename(Some(&gpui_kit::component::input::InputEvent::PressEnter { secondary: false, shift: false }), cx);
            self.focus.focus(window, cx);
        } else if let Some(edit) = self.store.read(cx).current_edit() {
            self.start_draft_name(cx);
            self.name_input.update(cx, |input, cx| {
                input.set_value(edit.name, window, cx);
                input.focus(window, cx);
            });
        }

        cx.notify();
    }

    /// 记下修改前的草稿名称，输入框失焦或按回车时据此保存
    pub(super) fn start_draft_name(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.store.read(cx).current_edit() {
            self.renaming = Some(CutRename { id: edit_id(&edit), original: edit.name, restored: false });
        }
    }

    /// 画幅下拉：跟随主轨首个片段，或固定为一种画幅
    pub(super) fn ratio_field(
        &self,
        id: &str,
        timeline: &Timeline,
        current: String,
        filled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut ratios = vec![(format!("{} · {current}", t("canvas.cut.ratioFollow")), String::new())];

        ratios.extend(RATIOS.into_iter().map(|ratio| (ratio.into(), ratio.into())));
        self.choice_field(
            id,
            ratios,
            timeline.ratio.clone().unwrap_or_default(),
            Some(current),
            filled,
            p,
            |this, value, cx| {
                this.store.update(cx, |store, cx| {
                    let mut timeline = store.current_timeline();

                    timeline.ratio = (!value.is_empty()).then(|| value.to_owned());
                    store.change(timeline, None, cx);
                })
            },
            cx,
        )
    }
}
