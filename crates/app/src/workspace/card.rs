//! 阶段卡的外框：`background` 底、圆角 20、描边，卡头高 52（20 的图标与标题，右侧为各阶段的操作与全屏按钮），其下为圆角 20、`surface` 85% 底的卡身；
//! 全屏时铺满画布区域，顶部两角保留圆角，按钮换成退出全屏

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::pages::widgets::ring;
use crate::stages::Stage;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

/// 哪张卡全屏：卡片读它决定外观，画布读它决定摆放
#[derive(Clone, Copy, Default)]
pub struct Fullscreen(pub bool);

impl Global for Fullscreen {}

impl Fullscreen {
    pub fn get(cx: &App) -> bool {
        cx.try_global::<Fullscreen>().is_some_and(|state| state.0)
    }

    pub fn set(value: bool, cx: &mut App) {
        cx.set_global(Fullscreen(value));
        cx.refresh_windows();
    }

    pub fn toggle(cx: &mut App) {
        Self::set(!Self::get(cx), cx);
    }
}

/// 卡头的 36 图标按钮：圆角 10、图标 20、`secondary`，悬停 `alpha1` 底
pub fn head_button(id: impl Into<ElementId>, p: Palette, name: &str, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .wash(p.alpha1)
        .child(icon(name, 20, p.secondary))
        .tooltip(crate::ui::tooltip::text(label))
}

#[derive(IntoElement)]
pub struct CardShell {
    stage: Stage,
    title: SharedString,
    title_extra: Option<AnyElement>,
    actions: Vec<AnyElement>,
    compact: bool,
    scroll: bool,
    body: Option<AnyElement>,
}

impl CardShell {
    pub fn new(stage: Stage, title: impl Into<SharedString>) -> Self {
        Self { stage, title: title.into(), title_extra: None, actions: Vec::new(), compact: false, scroll: true, body: None }
    }

    /// 标题右侧紧挨的内容
    pub fn title_extra(mut self, element: impl IntoElement) -> Self {
        self.title_extra = Some(element.into_any_element());
        self
    }

    /// 卡头右侧、全屏按钮之前的内容
    pub fn actions(mut self, items: impl IntoIterator<Item = AnyElement>) -> Self {
        self.actions.extend(items);
        self
    }

    /// 卡头高 44（资产卡），默认 52
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// 卡身自己负责滚动时关掉外包的滚动容器
    pub fn scroll(mut self, scroll: bool) -> Self {
        self.scroll = scroll;
        self
    }

    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }
}

impl RenderOnce for CardShell {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let fullscreen = Fullscreen::get(cx);
        let id = self.stage.label_key();
        let radius = px(20.);
        let body = self.body.unwrap_or_else(|| div().into_any_element());

        div()
            .id(SharedString::from(format!("card-{id}")))
            .v_flex()
            .size_full()
            .overflow_hidden()
            .bg(p.background)
            .shadow(ring(p))
            .rounded_t(radius)
            .when(!fullscreen, |card| card.rounded_b(radius))
            .child(
                div()
                    .h(px(if self.compact { 44. } else { 52. }))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(8.))
                    .pl(px(16.))
                    .child(icon(self.stage.icon(), 20, p.primary))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .t_body_strong()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.primary)
                            .child(self.title),
                    )
                    .children(self.title_extra)
                    .child(
                        div().ml_auto().flex_none().h_flex().items_center().gap(px(4.)).children(self.actions).child(
                            head_button(
                                "card-fullscreen",
                                p,
                                if fullscreen { "fullscreen-exit" } else { "fullscreen" },
                                t(if fullscreen { "agent.workspace.exitFullscreen" } else { "agent.workspace.fullscreen" }),
                            )
                            .on_click(|_, _, cx| Fullscreen::toggle(cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded_t(radius)
                    .when(!fullscreen, |body| body.rounded_b(radius))
                    .bg(p.surface.opacity(0.85))
                    .child(if self.scroll {
                        div()
                            .id(SharedString::from(format!("card-scroll-{id}")))
                            .size_full()
                            .overflow_scroll()
                            .child(body)
                            .into_any_element()
                    } else {
                        body
                    }),
            )
    }
}
