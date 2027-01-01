//! 分镜脚本节点的卡面：标题与三个步骤、打开脚本的按钮，以及拆解中的状态

use super::blank::{art, floating};
use super::*;
use crate::canvas::inspector::script::steps;
use crate::ui::motion::cubic_out;

/// 显示步骤与按钮所需的最小宽高
const ROOMY: XY = (284., 232.);

impl Canvas {
    /// 已有镜头的脚本
    pub(in crate::canvas) fn story_face(&self, node: &Value, (w, h): XY, p: Palette, cx: &Context<Self>) -> AnyElement {
        let id = key(node).to_owned();
        let doc = &node["script"];
        let count = |field: &str| array(&doc[field]).len();
        let title =
            [&doc["title"], &node["name"]].into_iter().map(|value| value.as_str().unwrap_or_default().trim()).find(|s| !s.is_empty());
        let title = title.map_or_else(|| t("desktop.canvas.script"), str::to_owned);
        let note = t_with(
            "desktop.canvas.board.summary",
            &[("shots", count("shots").to_string()), ("assets", (count("characters") + count("scenes")).to_string())],
        );
        let roomy = w >= ROOMY.0 && h >= ROOMY.1;
        let titled = w >= 120. && h >= 104.;
        let foot = if roomy {
            206.
        } else if titled {
            56.
        } else {
            0.
        };
        let space = h - foot;
        let factor = (space / 136.).min(w / 152.).clamp(0.05, 0.8);
        let busy = self.in_run(&id) || self.read_only;
        div()
            .size_full()
            .v_flex()
            .items_center()
            .child(div().flex_1().min_h_0().w_full().flex().items_center().justify_center().child(art("script", factor, p)))
            .when(titled, |d| {
                d.child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .px(px(24.))
                        .map(|d| if roomy { d.t_heading() } else { d.t_body_strong() })
                        .text_color(p.primary)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .mt(px(6.))
                        .mb(px(if roomy { 32. } else { 10. }))
                        .px(px(12.))
                        .t_caption()
                        .text_color(p.secondary)
                        .truncate()
                        .child(note),
                )
            })
            .when(roomy, |d| {
                d.child(steps::card(self.story_track(&id, doc, None), p)).child(
                    div().flex_none().w_full().px(px(24.)).pt(px(24.)).pb(px(24.)).child(
                        div()
                            .id("story-open")
                            .w_full()
                            .h(px(36.))
                            .h_flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .rounded(px(8.))
                            .bg(p.background)
                            .t_body()
                            .text_color(p.primary)
                            .child(icon("file-script", 20, p.primary))
                            .child(t("desktop.canvas.board.open"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(busy, |d| d.opacity(0.42))
                            .when(!busy, |d| {
                                d.cursor_pointer().hover(|d| d.bg(p.surface_hover)).active(|d| d.bg(p.surface_pressed)).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.select(vec![id.clone()], cx);
                                        this.open_script(window, cx);
                                    }),
                                )
                            }),
                    ),
                )
            })
            .into_any_element()
    }

    /// 拆解故事与拉片期间：插画、状态与往复的进度条，卡面上有一道缓慢掠过的光
    pub(in crate::canvas) fn story_pending(&self, id: &str, label: String, (w, h): XY, p: Palette, cx: &App) -> AnyElement {
        let still = cx.reduce_motion();
        let roomy = w >= 120. && h >= 120.;
        let foot = if roomy { 72. } else { 0. };
        let factor = ((h - foot) / 136.).min(w / 152.).clamp(0.05, 0.8);
        let sweep = div().absolute().top_0().h_full().w(relative(0.32)).rounded_full().bg(p.accent);
        let sweep = if still {
            sweep.left_0().into_any_element()
        } else {
            sweep
                .with_animation("story-sweep", Animation::new(Duration::from_millis(2800)).repeat(), |bar, t| {
                    bar.left(relative(0.68 * (1. - (t * std::f32::consts::TAU).cos()) / 2.))
                })
                .into_any_element()
        };
        let gleam = (!still).then(|| {
            let clear = p.surface_hover.opacity(0.);
            let band = |angle: f32, from, to| linear_gradient(angle, linear_color_stop(from, 0.), linear_color_stop(to, 1.));
            div()
                .absolute()
                .top_0()
                .h_full()
                .w(px(w * 0.9))
                .h_flex()
                .child(div().flex_1().h_full().bg(band(90., clear, p.surface_hover.opacity(0.7))))
                .child(div().flex_1().h_full().bg(band(90., p.surface_hover.opacity(0.7), clear)))
                .with_animation("story-gleam", Animation::new(Duration::from_millis(3600)).repeat(), move |d, t| {
                    d.left(px(w * (1.9 * cubic_out((t * 1.4).min(1.)) - 0.9)))
                })
        });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .children(gleam)
            .child(
                div()
                    .relative()
                    .size_full()
                    .v_flex()
                    .items_center()
                    .child(div().flex_1().min_h_0().flex().items_center().justify_center().child(floating(
                        id,
                        art("script", factor, p),
                        still,
                    )))
                    .when(roomy, |d| {
                        d.child(div().flex_none().max_w_full().px(px(12.)).t_caption().text_color(p.secondary).truncate().child(label))
                            .child(
                                div()
                                    .flex_none()
                                    .relative()
                                    .mt(px(24.))
                                    .mb(px(28.))
                                    .w(px((w - 48.).min(312.)))
                                    .h(px(4.))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .bg(p.surface_hover)
                                    .child(sweep),
                            )
                    }),
            )
            .into_any_element()
    }
}
