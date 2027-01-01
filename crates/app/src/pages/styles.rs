//! 风格库：按分类分页签，3 列横版图片，选中后确认，双击直接使用

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use shotpoet_core::agent::AgentStyle;

use super::widgets::cover;
use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::button;
use crate::ui::motion::enter;
use crate::ui::paper::pulse;
use crate::ui::picker::{GAP, INSET, Sheet, Tile, sunken_search};

/// 确认了一个风格，取消选择时为空
pub struct StylePicked(pub Option<AgentStyle>);

impl EventEmitter<StylePicked> for StyleDialog {}
impl EventEmitter<DismissEvent> for StyleDialog {}

const CATEGORIES: [(&str, &str); 4] = [
    ("all", "agent.styles.all"),
    ("live_action", "agent.styles.liveAction"),
    ("anime", "agent.styles.anime"),
    ("3d", "agent.styles.threeD"),
];
const COLUMNS: f32 = 3.;

pub struct StyleDialog {
    store: Entity<AppStore>,
    picked: Option<AgentStyle>,
    category: usize,
    query: Entity<InputState>,
    focus: FocusHandle,
}

impl StyleDialog {
    pub fn new(store: Entity<AppStore>, picked: Option<AgentStyle>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("agent.styles.search")));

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

        Self { store, picked, category: 0, query, focus }
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        cx.emit(StylePicked(self.picked.clone()));
        cx.emit(DismissEvent);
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
        let category = CATEGORIES[self.category].0;
        let shown: Vec<AgentStyle> = styles
            .iter()
            .flatten()
            .filter(|style| {
                (category == "all" || style.category == category) && (keyword.is_empty() || style.name.to_lowercase().contains(&keyword))
            })
            .cloned()
            .collect();
        let width = Sheet::width(window, 960.);
        let cell = ((width - INSET * 2. - GAP * (COLUMNS - 1.)) / COLUMNS * 50.).floor() / 50.;
        let size = (cell, (cell * 0.5625).round());
        let message = |text: String| div().pt(px(120.)).flex().justify_center().t_body().text_color(p.tertiary).child(text);
        let grid = || div().h_flex().flex_wrap().gap(px(GAP));

        let body =
            if styles.is_none() && failed {
                div()
                    .v_flex()
                    .items_center()
                    .gap(px(16.))
                    .child(message(t("agent.styles.loadFailed")))
                    .child(
                        button::outline("styles-retry", t("common.retry"))
                            .wide()
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.load_styles(true, cx)))),
                    )
                    .into_any_element()
            } else if styles.is_none() {
                grid()
                    .children((0..9usize).map(|index| {
                        pulse(("style-skeleton", index), div().w(px(size.0)).h(px(size.1)).rounded(px(12.)).bg(p.surface_hover))
                    }))
                    .into_any_element()
            } else if shown.is_empty() {
                message(t(if styles.as_ref().is_some_and(Vec::is_empty) { "agent.styles.empty" } else { "agent.styles.noMatch" }))
                    .into_any_element()
            } else {
                let tiles = shown
                    .into_iter()
                    .enumerate()
                    .map(|(index, style)| {
                        let selected = self.picked.as_ref().is_some_and(|picked| picked.key == style.key);
                        let image = cover(&images, (!style.cover.is_empty()).then_some(style.cover.as_str()));
                        let page = cx.weak_entity();
                        let tile = Tile::new(format!("style-{}", style.key), size, image)
                            .caption(style.name.clone())
                            .selected(selected)
                            .show(window, cx, move |clicks, _, cx| {
                                let _ = page.update(cx, |this, cx| {
                                    if clicks > 1 {
                                        this.picked = Some(style.clone());
                                        return this.accept(cx);
                                    }
                                    let same = this.picked.as_ref().is_some_and(|picked| picked.key == style.key);
                                    this.picked = (!same).then(|| style.clone());
                                    cx.notify();
                                });
                            });
                        enter(("style-tile", self.category * 1000 + index), index / 3, tile)
                    })
                    .collect::<Vec<_>>();
                grid().children(tiles).into_any_element()
            };

        let (tab, close, accept) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        Sheet::new((width, 738.), self.focus.clone(), body, move |_, cx| {
            let _ = close.update(cx, |_, cx| cx.emit(DismissEvent));
        })
        .tabs(CATEGORIES.iter().map(|(_, label)| t(label)).collect(), self.category, move |index, _, cx| {
            let _ = tab.update(cx, |this, cx| {
                this.category = index;
                cx.notify();
            });
        })
        .bar(vec![sunken_search("style-search", &self.query, None, p).into_any_element()])
        .status(self.picked.as_ref().map(|style| style.name.clone()).unwrap_or_default())
        .ok(t("common.confirm"), true, move |_, cx| {
            let _ = accept.update(cx, |this, cx| this.accept(cx));
        })
        .show(window, cx)
    }
}
