//! 风格库：宽 800、高 740 的对话框，分类标签、搜索框与 4 列竖版风格卡片

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::AgentStyle;

use super::widgets::cover;
use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::dialog::modal;
use crate::ui::icon;

/// 点选了一个风格
pub struct StylePicked(pub AgentStyle);

impl EventEmitter<StylePicked> for StyleDialog {}
impl EventEmitter<DismissEvent> for StyleDialog {}

const CATEGORIES: [(&str, &str); 4] = [
    ("all", "agent.styles.all"),
    ("live_action", "agent.styles.liveAction"),
    ("anime", "agent.styles.anime"),
    ("3d", "agent.styles.threeD"),
];

pub struct StyleDialog {
    store: Entity<AppStore>,
    value: Option<String>,
    category: &'static str,
    query: Entity<InputState>,
    focus: FocusHandle,
}

impl StyleDialog {
    pub fn new(store: Entity<AppStore>, value: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search")));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        store.update(cx, |store, cx| store.load_styles(false, cx));

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self { store, value, category: "all", query, focus }
    }
}

impl Render for StyleDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (styles, failed, images) = {
            let store = self.store.read(cx);
            (store.start.styles.clone(), store.start.styles_failed, store.images.clone())
        };
        let keyword = self.query.read(cx).value().trim().to_lowercase();
        let shown: Vec<AgentStyle> = styles
            .iter()
            .flatten()
            .filter(|style| {
                (self.category == "all" || style.category == self.category)
                    && (keyword.is_empty() || style.name.to_lowercase().contains(&keyword))
            })
            .cloned()
            .collect();
        let width = (f32::from(window.viewport_size().width) - 32.).min(800.);
        let item_width = (width - 48. - 36.) / 4.;
        let current = self.value.clone();

        let tabs = div().h_flex().gap(px(4.)).min_w_0().children(CATEGORIES.into_iter().map(|(value, label)| {
            let active = value == self.category;

            div()
                .id(value)
                .h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .px(px(12.))
                .rounded(px(12.))
                .t_body()
                .whitespace_nowrap()
                .cursor_pointer()
                .when(active, |tab| tab.bg(p.primary).text_color(p.inverse))
                .when(!active, |tab| tab.text_color(p.primary).hover(|tab| tab.bg(p.surface_hover)))
                .child(t(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.category = value;
                    cx.notify();
                }))
        }));

        let search = div()
            .h(px(38.))
            .w(px(180.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(12.))
            .bg(p.background)
            .text_color(p.disabled)
            .child(icon("search", 20, p.disabled))
            .child(Input::new(&self.query).appearance(false).bordered(false).aria_label(t("agent.styles.search")));

        let body = if styles.is_none() {
            if failed {
                div()
                    .v_flex()
                    .items_center()
                    .gap(px(16.))
                    .pt(px(64.))
                    .child(div().t_body().text_color(p.tertiary).child(t("agent.styles.loadFailed")))
                    .child(
                        div()
                            .id("styles-retry")
                            .h(px(36.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .rounded(px(12.))
                            .bg(p.surface_hover)
                            .t_body_strong()
                            .cursor_pointer()
                            .hover(|b| b.bg(p.surface_pressed))
                            .child(t("common.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.load_styles(true, cx)))),
                    )
                    .into_any_element()
            } else {
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(24.))
                    .children((0..8).map(|_| {
                        div()
                            .v_flex()
                            .gap(px(8.))
                            .w(px(item_width))
                            .child(div().w(px(item_width)).h(px(item_width / 3. * 4.)).rounded(px(10.)).bg(p.surface_hover))
                            .child(div().mx_auto().h(px(20.)).w(px(item_width * 0.6)).rounded_full().bg(p.surface_hover))
                    }))
                    .into_any_element()
            }
        } else if shown.is_empty() {
            div()
                .pt(px(64.))
                .flex()
                .justify_center()
                .t_body()
                .text_color(p.tertiary)
                .child(t(if styles.as_ref().is_some_and(Vec::is_empty) { "agent.styles.empty" } else { "agent.styles.noMatch" }))
                .into_any_element()
        } else {
            div()
                .h_flex()
                .flex_wrap()
                .gap_x(px(12.))
                .gap_y(px(24.))
                .children(shown.into_iter().map(|style| {
                    let selected = current.as_deref() == Some(style.key.as_str());
                    let picked = style.clone();
                    let ring = BoxShadow {
                        color: p.accent.into(),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(2.),
                        inset: false,
                    };
                    let image = cover(&images, (!style.cover.is_empty()).then_some(style.cover.as_str()));

                    div()
                        .id(SharedString::from(format!("style-{}", style.key)))
                        .group("style-card")
                        .v_flex()
                        .gap(px(8.))
                        .w(px(item_width))
                        .cursor_pointer()
                        .child(
                            div()
                                .w(px(item_width))
                                .h(px(item_width / 3. * 4.))
                                .rounded(px(10.))
                                .overflow_hidden()
                                .bg(p.background)
                                .when(selected, |cover| cover.shadow(vec![ring]))
                                .when(!selected, |cover| cover.group_hover("style-card", |cover| cover.shadow(p.popover())))
                                .child(image),
                        )
                        .child(div().w_full().px(px(4.)).truncate().text_center().t_body().child(style.name.clone()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StylePicked(picked.clone()));
                            cx.emit(DismissEvent);
                        }))
                }))
                .into_any_element()
        };

        let panel = div()
            .id("style-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(DismissEvent);
                }
            }))
            .relative()
            .v_flex()
            .w(px(width))
            .h((window.viewport_size().height - px(32.)).min(px(740.)))
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .child(div().absolute().top_0().left_0().right_0().h(px(60.)).bg(linear_gradient(
                180.,
                linear_color_stop(p.background, 0.),
                linear_color_stop(p.background.opacity(0.), 1.),
            )))
            .child(
                div()
                    .relative()
                    .h(px(60.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .pr(px(12.))
                    .pl(px(24.))
                    .child(div().t_heading().child(t("agent.styles.title")))
                    .child(
                        div()
                            .id("style-close")
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(p.surface)
                            .shadow(p.popover())
                            .cursor_pointer()
                            .hover(|b| b.bg(p.surface_hover))
                            .child(icon("close", 20, p.primary))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .mt(px(8.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(24.))
                    .child(tabs)
                    .child(search),
            )
            .child(div().id("style-list").mt(px(24.)).flex_1().min_h_0().px(px(24.)).pb(px(24.)).overflow_y_scroll().child(body));

        let entity = cx.entity();

        modal(window, p, panel, move |_, cx| entity.update(cx, |_, cx| cx.emit(DismissEvent))).into_any_element()
    }
}
