//! 导出对话框：分辨率、帧率与响度设置，导出进度与失败原因；成片在本机合成，写在本机项目目录或上传云端

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::Timeline;
use shotpoet_exporter::Toolchain;

use super::preview::duration_label;
use crate::i18n::{t, t_with};
use crate::stages::thumb;
use crate::store::{AppStore, ExportPhase, ExportRequest, MissingShot, default_resolution, export_check};
use crate::theme::{Palette, ThemeExt, Typography};

pub const RESOLUTIONS: [&str; 4] = ["720p", "1080p", "2K", "4K"];
pub const FRAME_RATES: [u32; 3] = [24, 30, 60];

/// 对话框的关闭请求
pub enum ExportDialogEvent {
    Close,
}

impl EventEmitter<ExportDialogEvent> for ExportDialog {}

/// 居中弹窗：外壳（遮罩与居中）用 `ui::dialog::modal`，这里给出弹窗面板；`width` 为面板宽度，`on_backdrop` 为点击遮罩的动作
pub fn modal(
    window: &Window,
    p: Palette,
    width: f32,
    radius: f32,
    padding: f32,
    content: impl IntoElement,
    on_backdrop: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let size = window.viewport_size();
    let panel = div()
        .id("modal-popup")
        .w(px(width.min(f32::from(size.width) - 32.0)))
        .max_h(px(f32::from(size.height) - 32.0))
        .overflow_y_scroll()
        .p(px(padding))
        .rounded(px(radius))
        .bg(p.surface)
        .text_color(p.primary)
        .shadow(p.dialog())
        .child(content);

    crate::ui::dialog::modal(window, p, panel, on_backdrop)
}

/// 分段控件：轨道 `surface_hover`，选中块 `surface` 加浅投影
pub fn segmented(
    id: &'static str,
    p: Palette,
    options: Vec<(String, bool, bool)>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static + Clone,
) -> impl IntoElement {
    div().id(id).flex().p(px(2.)).rounded(px(12.)).bg(p.surface_hover).children(options.into_iter().enumerate().map(
        |(index, (label, selected, disabled))| {
            let on_select = on_select.clone();

            div()
                .id(SharedString::from(format!("{id}-{index}")))
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .t_body()
                .whitespace_nowrap()
                .text_color(if disabled { p.disabled } else { p.primary })
                .when(selected, |item| item.bg(p.slider()).shadow(p.thumb()))
                .when(!disabled, |item| item.cursor_pointer().on_click(move |_, window, cx| on_select(index, window, cx)))
                .child(label)
        },
    ))
}

/// 开关 32 x 20：关闭为 `border`，开启为 `accent`
pub fn switch(id: &'static str, p: Palette, on: bool, on_toggle: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    div()
        .id(id)
        .w(px(32.))
        .h(px(20.))
        .flex_none()
        .rounded_full()
        .relative()
        .cursor_pointer()
        .bg(if on { p.accent } else { p.border })
        .child(div().absolute().top(px(2.)).left(px(if on { 14. } else { 2. })).size(px(16.)).rounded_full().bg(p.surface))
        .on_click(move |_, window, cx| on_toggle(window, cx))
}

/// 导出对话框的取消按钮：高 32、圆角 10、`alpha2` 内描边
pub fn outline_button(id: &'static str, p: Palette, label: String, disabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .flex_none()
        .px(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .t_body_strong()
        .text_color(p.primary)
        .border_1()
        .border_color(p.alpha2)
        .when(disabled, |button| button.opacity(0.48))
        .when(!disabled, |button| button.cursor_pointer().hover(|style| style.border_color(p.border)).active(|style| style.opacity(0.9)))
        .child(label)
}

/// 主按钮：高 32、`primary` 底、`inverse` 字
pub fn solid_button(id: &'static str, p: Palette, label: String, disabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .flex_none()
        .px(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .t_body_strong()
        .bg(p.primary)
        .text_color(p.inverse)
        .when(disabled, |button| button.opacity(0.48))
        .when(!disabled, |button| button.cursor_pointer().hover(|style| style.opacity(0.88)).active(|style| style.opacity(0.8)))
        .child(label)
}

pub struct ExportDialog {
    store: Entity<AppStore>,
    edit: String,
    project: String,
    timeline: Timeline,
    ratio: f64,
    ratio_label: String,
    resolution: &'static str,
    fps: u32,
    normalize: bool,
    duration: f64,
    missing: Vec<MissingShot>,
    invalid: usize,
    supported: bool,
    started: bool,
    focus: FocusHandle,
}

impl ExportDialog {
    /// 为剪辑方案 `edit` 的时间线打开导出对话框；`episode` 为方案所属集（合集方案为空）
    pub fn new(store: Entity<AppStore>, edit: &str, episode: &str, timeline: Timeline, cx: &mut Context<Self>) -> Self {
        let (project, format, missing, invalid, duration) = {
            let source = store.read(cx);
            let board = source.board.clone().unwrap_or_default();
            let (missing, invalid) = export_check(&board, episode, &timeline);

            (
                board.project.name.clone(),
                source.cut_format(&board, episode, &timeline),
                missing,
                invalid,
                source.timeline_seconds(&timeline),
            )
        };

        cx.observe(&store, |this, store, cx| {
            let idle = store.read(cx).export.job.is_none();

            if this.started && idle {
                cx.emit(ExportDialogEvent::Close);
            }

            cx.notify();
        })
        .detach();

        Self {
            store,
            edit: edit.to_owned(),
            project,
            timeline,
            ratio: format.ratio,
            ratio_label: format.ratio_label,
            resolution: default_resolution(&format.resolution),
            fps: 30,
            normalize: true,
            duration,
            missing,
            invalid,
            supported: Toolchain::locate(None).is_ok(),
            started: false,
            focus: cx.focus_handle(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).export.job.as_ref().is_some_and(|job| job.busy())
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }

        self.store.update(cx, |store, cx| store.dismiss_export(cx));
        cx.emit(ExportDialogEvent::Close);
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        self.started = true;

        let request = ExportRequest {
            edit: self.edit.clone(),
            project: self.project.clone(),
            timeline: self.timeline.clone(),
            ratio: self.ratio,
            resolution: self.resolution.to_owned(),
            fps: self.fps,
            normalize: self.normalize,
        };

        self.store.update(cx, |store, cx| store.start_export(request, cx));
    }
}

impl Render for ExportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (phase, images, fits) = {
            let source = self.store.read(cx);

            (
                source.export.job.as_ref().map(|job| job.phase.clone()),
                source.images.clone(),
                source.export_fits(self.resolution, self.duration),
            )
        };
        let busy = matches!(phase, Some(ref phase) if !matches!(phase, ExportPhase::Failed(_)));
        let rendering = matches!(phase, Some(ExportPhase::Rendering(_)));
        let failed = match &phase {
            Some(ExportPhase::Failed(message)) => Some(message.clone()),
            _ => None,
        };
        let entity = cx.entity();

        let section = |label: String| div().text_color(p.secondary).t_caption().child(label);

        let resolution = div().v_flex().gap(px(8.)).child(section(t("agent.editing.resolution"))).child(segmented(
            "export-resolution",
            p,
            RESOLUTIONS.iter().map(|name| ((*name).to_owned(), *name == self.resolution, busy)).collect(),
            {
                let entity = entity.clone();

                move |index, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.resolution = RESOLUTIONS[index];
                        cx.notify();
                    })
                }
            },
        ));
        let rates = div().v_flex().gap(px(8.)).child(section(t("agent.editing.frameRate"))).child(segmented(
            "export-fps",
            p,
            FRAME_RATES.iter().map(|rate| (format!("{rate} fps"), *rate == self.fps, busy)).collect(),
            {
                let entity = entity.clone();

                move |index, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.fps = FRAME_RATES[index];
                        cx.notify();
                    })
                }
            },
        ));
        let normalize = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .t_body()
            .child(
                div()
                    .v_flex()
                    .child(t("agent.editing.normalize"))
                    .child(div().t_caption().text_color(p.tertiary).child(t("agent.editing.normalizeHint"))),
            )
            .child(switch("export-normalize", p, self.normalize, {
                let entity = entity.clone();

                move |_, cx| {
                    entity.update(cx, |this, cx| {
                        if !this.busy(cx) {
                            this.normalize = !this.normalize;
                            cx.notify();
                        }
                    })
                }
            }));
        let seconds = (self.duration * 10.0).round() / 10.0;
        let output = div()
            .h(px(48.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(16.))
            .rounded(px(8.))
            .bg(p.background)
            .t_body_strong()
            .child(div().text_color(p.tertiary).child(t("agent.editing.output")))
            .child(div().min_w_0().truncate().text_color(p.secondary).child(t_with(
                "agent.editing.outputSpec",
                &[("ratio", self.ratio_label.clone()), ("resolution", self.resolution.to_owned()), ("seconds", format!("{seconds:.1}"))],
            )));

        let missing = (!self.missing.is_empty()).then(|| {
            div().v_flex().gap(px(8.)).child(div().t_body_strong().text_color(p.tertiary).child(t("agent.editing.missingShots"))).child(
                div().v_flex().rounded(px(8.)).bg(p.background).px(px(16.)).children(self.missing.iter().enumerate().map(
                    |(index, shot)| {
                        let last = index + 1 == self.missing.len();

                        div()
                            .h(px(48.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(!last, |row| row.border_b_1().border_color(p.alpha1))
                            .child(thumb(&images, shot.cover.as_deref(), px(18.), px(32.)))
                            .child(div().flex_1().min_w_0().truncate().t_body().child(shot.label.clone()))
                            .child(div().flex_none().t_caption().text_color(p.tertiary).child(duration_label(shot.seconds)))
                    },
                )),
            )
        });

        let progress = busy.then(|| {
            let fraction = match &phase {
                Some(ExportPhase::Rendering(value)) => *value,
                Some(ExportPhase::Uploading | ExportPhase::Saving) => 1.0,
                _ => 0.0,
            };
            let label = match &phase {
                Some(ExportPhase::Uploading) => t("agent.editing.uploading"),
                Some(ExportPhase::Saving) => t("agent.editing.saving"),
                _ => t_with("agent.editing.exportProgress", &[("percent", format!("{}", (fraction * 100.0).round() as u32))]),
            };

            div()
                .v_flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .t_caption()
                        .text_color(p.secondary)
                        .child(label)
                        .child(t("agent.editing.keepOpen")),
                )
                .child(
                    div()
                        .relative()
                        .h(px(6.))
                        .w_full()
                        .rounded_full()
                        .overflow_hidden()
                        .bg(p.surface_hover)
                        .child(div().absolute().top_0().bottom_0().left_0().w(relative(fraction as f32)).rounded_full().bg(p.accent)),
                )
        });

        let can_run = !busy && self.invalid == 0 && self.supported && fits && self.duration > 0.0;
        let left = if rendering {
            outline_button("export-stop", p, t("agent.editing.stopExport"), false)
        } else {
            outline_button("export-cancel", p, t("agent.editing.cancel"), busy)
        };
        let left = left.on_click(cx.listener(move |this, _, _, cx| {
            if rendering {
                this.store.update(cx, |store, cx| store.cancel_export(cx));
            } else {
                this.close(cx);
            }
        }));
        let right = solid_button(
            "export-run",
            p,
            t(if failed.is_none() {
                "agent.editing.confirmExport"
            } else if self.store.read(cx).retries_upload(self.resolution, self.fps, self.normalize) {
                "agent.editing.retryUpload"
            } else {
                "agent.editing.retry"
            }),
            !can_run,
        )
        .when(can_run, |button| button.on_click(cx.listener(|this, _, _, cx| this.run(cx))));

        let body = div()
            .track_focus(&self.focus)
            .key_context("ExportDialog")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .v_flex()
            .child(div().t_heading().child(t("agent.editing.checkTitle")))
            .child(
                div()
                    .mt(px(16.))
                    .v_flex()
                    .gap(px(16.))
                    .child(resolution)
                    .child(rates)
                    .child(normalize)
                    .child(output)
                    .children(missing)
                    .when(self.invalid > 0, |column| {
                        column.child(
                            div()
                                .t_body()
                                .text_color(p.warning)
                                .child(t_with("agent.editing.invalidClips", &[("count", self.invalid.to_string())])),
                        )
                    })
                    .when(!self.supported, |column| {
                        column.child(div().t_body().text_color(p.warning).child(t("agent.editing.exportUnsupported")))
                    })
                    .when(self.supported && !fits, |column| {
                        column.child(
                            div()
                                .t_body()
                                .text_color(p.warning)
                                .child(t_with("agent.editing.exportTooLong", &[("resolution", self.resolution.to_owned())])),
                        )
                    })
                    .children(failed.map(|message| div().t_body().text_color(p.warning).child(message)))
                    .children(progress),
            )
            .child(div().mt(px(24.)).flex().justify_end().gap(px(8.)).child(left).child(right));

        let entity = cx.entity();

        modal(window, p, 420., 20., 24., body, move |window, cx| {
            entity.update(cx, |this, cx| {
                if !this.busy(cx) {
                    crate::ui::dialog::leave_in(window, cx, |this, _, cx| this.close(cx));
                }
            })
        })
    }
}
