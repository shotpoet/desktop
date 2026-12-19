//! 起始输入框的模型按钮与模型弹层：`Auto` 开关、图片与视频分段、搜索与模型列表

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::models::{Kind, Model, default_model};

use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::popup::{Align, BoundsCell, Place, Side, popup};
use crate::ui::segmented::segmented_grid;
use crate::ui::switch::switch;

/// 所选的图片与视频模型，`auto` 表示交给 Agent 选
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub image: String,
    pub video: String,
}

impl Default for Picked {
    fn default() -> Self {
        Self { image: "auto".into(), video: "auto".into() }
    }
}

impl Picked {
    pub fn auto(&self) -> bool {
        self.is_auto(&self.image) && self.is_auto(&self.video)
    }

    fn is_auto(&self, id: &str) -> bool {
        id.is_empty() || id == "auto"
    }
}

pub struct Changed(pub Picked);

impl EventEmitter<Changed> for ModelMenu {}

pub struct ModelMenu {
    store: Entity<AppStore>,
    picked: Picked,
    open: bool,
    kind: Kind,
    query: Entity<InputState>,
    /// 按钮在窗口中的位置，弹层据此决定高度
    bounds: BoundsCell,
}

impl ModelMenu {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search")));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        Self { store, picked: Picked::default(), open: false, kind: Kind::Image, query, bounds: Default::default() }
    }

    pub fn picked(&self) -> Picked {
        self.picked.clone()
    }

    fn set(&mut self, picked: Picked, cx: &mut Context<Self>) {
        self.picked = picked.clone();
        cx.emit(Changed(picked));
        cx.notify();
    }

    fn option(&self, model: &Model, checked: bool, disabled: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let id = model.id.clone();
        let kind = model.kind;
        let refs = model.capabilities_by_input.values().map(|c| c.max_references).max().unwrap_or(model.capabilities.max_references);
        let mut tags: Vec<String> = Vec::new();
        if refs > 0 {
            tags.push(t("composer.tags.imageRef"));
        }
        if model.capabilities_by_input.contains_key(&shotpoet_core::api::models::InputMode::Frames) {
            tags.push(t("composer.frames.button"));
        }
        if model.capabilities_by_input.get(&shotpoet_core::api::models::InputMode::Video).is_some_and(|c| c.max_videos > 0) {
            tags.push(t("composer.tags.videoRef"));
        }
        if model.capabilities_by_input.get(&shotpoet_core::api::models::InputMode::Video).is_some_and(|c| c.max_audios > 0) {
            tags.push(t("composer.tags.audioRef"));
        }
        let price = model.starting_price();
        let dim = if disabled { 0.48 } else { 1. };

        div()
            .id(SharedString::from(format!("model-{}", model.id)))
            .relative()
            .w_full()
            .py(px(8.))
            .pr(px(32.))
            .pl(px(8.))
            .rounded(px(12.))
            .when(checked, |row| row.bg(p.surface_hover))
            .when(!checked && !disabled, |row| row.cursor_pointer().hover(|row| row.bg(p.surface_hover)))
            .child(
                div()
                    .h(px(20.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .opacity(dim)
                    .child(icon(if kind == Kind::Video { "type-video" } else { "image-sparkle" }, 20, p.primary))
                    .child(div().min_w_0().truncate().t_body().child(model.name.clone()))
                    .when(model.is_subscription || model.is_new, |row| {
                        row.child(
                            div()
                                .h_flex()
                                .gap(px(4.))
                                .flex_none()
                                .when(model.is_subscription, |row| {
                                    row.child(
                                        div().size(px(16.)).flex().items_center().justify_center().rounded_full().bg(p.accent).child(icon(
                                            "upgrade-mini",
                                            12,
                                            p.inverse,
                                        )),
                                    )
                                })
                                .when(model.is_new, |row| {
                                    row.child(
                                        div()
                                            .h(px(16.))
                                            .min_w(px(34.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded_full()
                                            .bg(p.tertiary)
                                            .px(px(6.))
                                            .t_label()
                                            .text_color(p.inverse)
                                            .child(t("composer.newTag")),
                                    )
                                }),
                        )
                    }),
            )
            .when(!model.description.is_empty(), |row| {
                row.child(div().mt(px(4.)).t_label().text_color(p.tertiary).opacity(dim).line_clamp(2).child(model.description.clone()))
            })
            .when(price.is_some() || !tags.is_empty(), |row| {
                row.child(
                    div()
                        .mt(px(4.))
                        .h_flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .opacity(dim)
                        .children(price.map(|price| {
                            div()
                                .h(px(16.))
                                .h_flex()
                                .items_center()
                                .gap(px(2.))
                                .pr(px(6.))
                                .pl(px(2.))
                                .rounded_full()
                                .bg(p.alpha1)
                                .t_label()
                                .text_color(p.secondary)
                                .child(icon("credit-solid", 12, p.tertiary))
                                .child(if kind == Kind::Video {
                                    t_with_price("composer.perSecond", price)
                                } else {
                                    crate::ui::compact_credits(price)
                                })
                        }))
                        .children(tags.into_iter().map(|tag| {
                            div()
                                .h(px(16.))
                                .flex()
                                .items_center()
                                .px(px(6.))
                                .rounded_full()
                                .bg(p.alpha1)
                                .t_label()
                                .text_color(p.secondary)
                                .child(tag)
                        })),
                )
            })
            .child(div().absolute().top(px(10.)).right(px(10.)).when(!checked, |mark| mark.invisible()).child(icon("check", 16, p.accent)))
            .when(!disabled, |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    let mut picked = this.picked.clone();
                    if kind == Kind::Image {
                        picked.image = id.clone();
                    } else {
                        picked.video = id.clone();
                    }
                    this.open = false;
                    this.set(picked, cx);
                }))
            })
    }

    fn panel(&self, p: crate::theme::Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = 528f32.min(f32::from(window.viewport_size().height) - 32.);
        let models = self.store.read(cx).start.models.clone();
        let keyword = self.query.read(cx).value().trim().to_lowercase();
        let auto = self.picked.auto();
        let defaults = (
            default_model(&models, Kind::Image).map(|m| m.id.clone()).unwrap_or_default(),
            default_model(&models, Kind::Video).map(|m| m.id.clone()).unwrap_or_default(),
        );
        let current = if auto {
            if self.kind == Kind::Image { defaults.0.clone() } else { defaults.1.clone() }
        } else if self.kind == Kind::Image {
            self.picked.image.clone()
        } else {
            self.picked.video.clone()
        };
        let shown: Vec<&Model> = models
            .iter()
            .filter(|m| {
                m.kind == self.kind
                    && (keyword.is_empty() || m.name.to_lowercase().contains(&keyword) || m.description.to_lowercase().contains(&keyword))
            })
            .collect();
        let label = if self.kind == Kind::Image { t("common.image") } else { t("common.video") };

        div()
            .relative()
            .w(px(400.))
            .h(px(height))
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .text_color(p.primary)
            .occlude()
            .child(
                div()
                    .id("model-list")
                    .size_full()
                    .px(px(16.))
                    .pt(px(100.))
                    .pb(px(16.))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .h(px(36.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(8.))
                            .pr(px(12.))
                            .rounded(px(12.))
                            .bg(p.surface)
                            .shadow(super::widgets::ring(p))
                            .child(icon("search", 20, p.disabled))
                            .child(Input::new(&self.query).appearance(false).bordered(false).aria_label(t("composer.searchModels"))),
                    )
                    .child(div().py(px(8.)).t_caption().text_color(p.tertiary).child(label))
                    .child(if shown.is_empty() {
                        div()
                            .py(px(16.))
                            .flex()
                            .justify_center()
                            .t_caption()
                            .text_color(p.tertiary)
                            .child(t("composer.noModels"))
                            .into_any_element()
                    } else {
                        {
                            let mut rows = Vec::new();
                            for model in shown {
                                rows.push(self.option(model, model.id == current, auto, cx).into_any_element());
                            }
                            div().v_flex().gap(px(4.)).children(rows).into_any_element()
                        }
                    }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .p(px(16.))
                    .bg(linear_gradient(180., linear_color_stop(p.surface, 0.5), linear_color_stop(p.surface.opacity(0.), 1.)))
                    .child(
                        div()
                            .h(px(20.))
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(div().t_body().child(t("composer.models")))
                            .child({
                                let entity = cx.entity();

                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .t_body()
                                    .text_color(p.secondary)
                                    .child(t("agent.composer.auto"))
                                    .child(switch("model-auto-switch", auto, window, cx, move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            let next = if this.picked.auto() {
                                                Picked { image: defaults.0.clone(), video: defaults.1.clone() }
                                            } else {
                                                Picked::default()
                                            };
                                            this.set(next, cx);
                                        })
                                    }))
                            }),
                    )
                    .child(div().mt(px(8.)).child({
                        let entity = cx.entity();

                        segmented_grid(
                            "model-kind",
                            vec![(Kind::Image, t("common.image").into()), (Kind::Video, t("common.video").into())],
                            &["cat-image", "cat-video"],
                            &self.kind,
                            2,
                            cx,
                            move |kind, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.kind = kind;
                                    cx.notify();
                                })
                            },
                        )
                    })),
            )
    }
}

fn t_with_price(key: &str, price: i64) -> String {
    crate::i18n::t_with(key, &[("price", crate::ui::compact_credits(price))])
}

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let auto = self.picked.auto();

        let trigger = if auto {
            div()
                .id("model-button")
                .h(px(36.))
                .flex_none()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .pl(px(8.))
                .pr(px(12.))
                .rounded_full()
                .t_body()
                .cursor_pointer()
                .when(self.open, |b| b.bg(p.surface_hover))
                .hover(|b| b.bg(p.surface_hover))
                .child(icon("cube", 20, p.primary))
                .child(t("agent.composer.auto"))
        } else {
            div()
                .id("model-button")
                .size(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.accent.opacity(if self.open { 0.16 } else { 0.08 }))
                .cursor_pointer()
                .hover(|b| b.bg(p.accent.opacity(0.16)))
                .child(icon("cube", 20, p.accent))
        }
        .on_click(cx.listener(|this, _, _, cx| {
            this.open = !this.open;
            cx.notify();
        }));
        let trigger = div().relative().child(trigger).child(self.bounds.track());

        div().relative().flex_none().child(trigger).when(self.open, |wrapper| {
            // 下方放得下就在下方，否则上方，都放不下时在按钮右侧并贴着窗口上下边缘移动
            let target = self.bounds.get();
            let win_h = f32::from(window.viewport_size().height);
            let below = win_h - f32::from(target.bottom()) - 24.;
            let above = f32::from(target.top()) - 24.;
            let side = if below >= 528. {
                Side::Below
            } else if above >= 528. {
                Side::Above
            } else {
                Side::Right
            };
            let panel = self.panel(p, window, cx).into_any_element();
            let entity = cx.entity();
            let dismiss = move |_: &mut Window, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.open = false;
                    cx.notify();
                })
            };

            wrapper.child(popup(window, cx, target, Place::new(side, Align::Start, 8.), panel, dismiss))
        })
    }
}
