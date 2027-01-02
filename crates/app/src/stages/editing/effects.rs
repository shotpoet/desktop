//! 素材面板的转场、特效与调节页，与属性面板里的效果、蒙版、抠像、防抖等分组

use crate::ui::wash::Wash as _;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use futures::StreamExt as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{
    BLENDS, CURVE_PRESETS, CUTOUT_SUBJECTS, Curve, Cutout, Effect, FILTER_PRESETS, Fx, Item, MASK_SHAPES, Mask, PACK_BASE, Stabilize,
    TRANSITION_KINDS, TransitionPlace, curve_of, edge_transition_kinds, edit_fx,
};
use shotpoet_engine::{Control, Pack, PackKind, Step, pack, packs, param_value};

use super::material::hint;
use super::timeline::{transition_label, transition_value};
use super::widgets::{Tip, drop_button, field, inset_ring2, reset_button, soft_button, switch, tool_button};
use super::{EditingStage, MaterialTab};
use crate::i18n::{t, t_or, t_with};
use crate::store::{Analysis, PreviewEvent};
use crate::theme::{Palette, Typography};

/// 参数的写入：参数名与新的取值
type ParamApply = Rc<dyn Fn(&mut EditingStage, &str, f64, &mut Context<EditingStage>)>;

/// 效果页的状态：已经画好的缩略图
#[derive(Default)]
pub(crate) struct EffectsPage {
    started: bool,
    ready: bool,
    cards: HashMap<String, PathBuf>,
}

/// 左侧的一个分栏
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Basic,
    /// 某一类效果包里的一个分类
    Packs(PackKind, &'static str),
    /// 全部音频效果
    Sound,
}

/// 某一类效果包的分类，「基础」排在最前
fn categories(kind: PackKind) -> Vec<&'static str> {
    let mut found: Vec<&'static str> = Vec::new();

    for pack in packs().iter().filter(|pack| pack.kind == kind) {
        if !found.contains(&pack.category.as_str()) {
            found.push(&pack.category);
        }
    }

    found.sort_by_key(|category| *category != "Basic");
    found
}

/// 上游的英文标签换成语言包里的键：`Blur Frame` 为 `blurFrame`
pub(crate) fn slug(label: &str) -> String {
    let words = label.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());

    words
        .enumerate()
        .map(|(index, word)| {
            let word = word.to_lowercase();

            if index == 0 { word } else { word[..1].to_uppercase() + &word[1..] }
        })
        .collect()
}

/// 语言包里没有的效果显示上游的名称
pub(super) fn pack_name(pack: &Pack) -> String {
    t_or(&format!("effects.names.{}", pack.id.trim_start_matches("concat.")), &pack.name)
}

fn label_of(group: &str, label: &str) -> String {
    t_or(&format!("effects.{group}.{}", slug(label)), label)
}

fn shown(value: f64, step: f64, unit: &str) -> String {
    let number = if step >= 1.0 { format!("{}", value.round() as i64) } else { format!("{}", (value * 100.0).round() / 100.0) };

    match unit {
        "" => number,
        "°" => format!("{number}{unit}"),
        _ => format!("{number} {unit}"),
    }
}

fn percent(value: f64) -> String {
    format!("{} %", (value * 100.0).round() as i64)
}

/// 文字选项：高 36、圆角 8，选中为 2px `accent` 描边
fn chip(id: impl Into<ElementId>, label: String, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .rounded(px(8.))
        .bg(p.surface_hover)
        .t_caption()
        .text_color(p.primary)
        .cursor_pointer()
        .when(active, |chip| chip.shadow(vec![inset_ring2(p.accent)]))
        .wash(p.surface_pressed)
        .child(div().min_w_0().truncate().child(label.clone()))
        .tip(label)
}

impl EditingStage {
    /// 首次打开效果页时读取效果包，缺少的缩略图在后台画好后陆续换上
    fn load_packs(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.effects.started, true) {
            return;
        }

        let (send, mut receive) = futures::channel::mpsc::unbounded();

        std::thread::spawn(move || {
            packs();

            let _ = send.unbounded_send(shotpoet_engine::thumbnails());

            shotpoet_engine::draw_thumbnails(|| {
                let _ = send.unbounded_send(shotpoet_engine::thumbnails());
            });
        });

        cx.spawn(async move |this, cx| {
            while let Some(cards) = receive.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.effects.ready = true;
                    this.effects.cards = cards.into_iter().collect();
                    cx.notify();
                });

                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 转场、特效与调节页的分栏
    fn sides_of(&self) -> Vec<Side> {
        let packs = |kind| -> Vec<Side> {
            if self.effects.ready { categories(kind).into_iter().map(|category| Side::Packs(kind, category)).collect() } else { Vec::new() }
        };

        match self.tab {
            MaterialTab::Transition => [vec![Side::Basic], packs(PackKind::Transition)].concat(),
            MaterialTab::Adjust => [vec![Side::Basic], packs(PackKind::Filter)].concat(),
            MaterialTab::Effect if self.effects.ready => [packs(PackKind::Effect), vec![Side::Sound]].concat(),
            _ => Vec::new(),
        }
    }

    /// 分栏的名称：内置的一组为「内置」，效果包按上游的分类
    pub(super) fn pack_sides(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        self.load_packs(cx);
        self.sides_of()
            .into_iter()
            .map(|side| match side {
                Side::Basic => t("desktop.cut.side.builtin"),
                Side::Packs(_, category) => label_of("categories", category),
                Side::Sound => t("effects.tabs.audio"),
            })
            .collect()
    }

    /// 转场页：先选位置（片头、接缝或片尾），再点内置转场或效果包
    pub(super) fn transition_tab(&mut self, side: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match self.sides_of().get(side) {
            Some(Side::Packs(kind, category)) => self.pack_page(*kind, category, p, cx),
            _ => self.basic_transitions(p, cx).into_any_element(),
        }
    }

    /// 特效页：画面特效与音频特效，点击用到选中的片段，再点一次移除
    pub(super) fn effect_tab(&mut self, side: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match self.sides_of().get(side) {
            Some(Side::Packs(kind, category)) => self.pack_page(*kind, category, p, cx),
            Some(Side::Sound) => {
                let active = self.active_packs(PackKind::Audio, cx);
                let cards: Vec<_> = packs()
                    .iter()
                    .filter(|pack| pack.kind == PackKind::Audio)
                    .map(|pack| self.pack_card(pack, active.contains(&pack.id), p, cx))
                    .collect();

                div().v_flex().gap(px(12.)).child(note(p)).child(div().grid().grid_cols(2).gap(px(8.)).children(cards)).into_any_element()
            }
            _ => hint(t("common.loading"), p).into_any_element(),
        }
    }

    /// 调节页：内置滤镜与滤镜包
    pub(super) fn adjust_tab(&mut self, side: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match self.sides_of().get(side) {
            Some(Side::Packs(kind, category)) => self.pack_page(*kind, category, p, cx),
            _ => self.basic_filters(p, cx).into_any_element(),
        }
    }

    /// 某一类效果包里的一个分类
    fn pack_page(&self, kind: PackKind, category: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let active = self.active_packs(kind, cx);
        let cards: Vec<_> = packs()
            .iter()
            .filter(|pack| pack.kind == kind && pack.category == category)
            .map(|pack| self.pack_card(pack, active.contains(&pack.id), p, cx))
            .collect();

        div()
            .v_flex()
            .gap(px(12.))
            .child(note(p))
            .child(div().grid().grid_cols(3).gap_x(px(8.)).gap_y(px(10.)).children(cards))
            .into_any_element()
    }

    fn pack_card(&self, pack: &'static Pack, active: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = SharedString::from(format!("pack-{}", pack.id));
        let name = pack_name(pack);
        let click = cx.listener(move |this, _, _, cx| {
            let all = this.all_joins;

            this.store.update(cx, |store, cx| {
                if pack.kind == PackKind::Transition {
                    let effect = Effect { id: pack.id.clone(), ..Default::default() };

                    store.apply_transition(Some(PACK_BASE), TransitionPlace::Join, all, Some(&effect), cx);
                } else {
                    store.apply_pack(pack, cx);
                }
            });
        });

        if pack.kind == PackKind::Audio {
            return chip(id, name, active, p).on_click(click).into_any_element();
        }

        div()
            .id(id)
            .v_flex()
            .min_w_0()
            .gap_1()
            .cursor_pointer()
            .hover(|style| style.opacity(0.85))
            .child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(1.)
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.surface_hover)
                    .when_some(self.effects.cards.get(&pack.id).cloned(), |card, path| {
                        card.child(img(path).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover))
                    })
                    .when(active, |card| card.child(div().absolute().inset_0().rounded(px(8.)).border_2().border_color(p.accent))),
            )
            .child(
                div()
                    .w_full()
                    .px(px(2.))
                    .t_caption()
                    .text_color(if active { p.primary } else { p.secondary })
                    .truncate()
                    .child(name.clone()),
            )
            .tip(name)
            .on_click(click)
            .into_any_element()
    }

    /// 已经用在目标片段上的效果包
    fn active_packs(&self, kind: PackKind, cx: &App) -> Vec<String> {
        let store = self.store.read(cx);
        let timeline = store.current_timeline();
        let items = timeline.tracks.iter().flat_map(|track| &track.items);

        if kind == PackKind::Transition {
            let layout = store.current_layout(&timeline);
            let target = shotpoet_editor::join_at(&timeline, &layout, &store.editing.selected, store.editing.playhead);

            return items
                .filter(|item| Some(&item.key) == target.as_ref())
                .filter_map(shotpoet_editor::transition_pack)
                .map(|pack| pack.id.clone())
                .collect();
        }

        let targets = store.effect_targets(&timeline, kind == PackKind::Audio);

        items
            .filter(|item| targets.first() == Some(&item.key))
            .filter_map(|item| item.fx.as_ref())
            .flat_map(|fx| fx.effects.iter().map(|effect| effect.id.clone()))
            .collect()
    }

    /// 基础转场：先选位置（片头、接缝或片尾），再点无或各种转场，接缝可打开「应用到全部接缝」
    fn basic_transitions(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let place = self.place;
        let all = self.all_joins;
        let kinds = if place == TransitionPlace::Join { TRANSITION_KINDS.to_vec() } else { edge_transition_kinds() };
        let places = [
            (TransitionPlace::Intro, "agent.editing.places.intro"),
            (TransitionPlace::Join, "agent.editing.places.join"),
            (TransitionPlace::Outro, "agent.editing.places.outro"),
        ];
        let choices = std::iter::once(None).chain(kinds.into_iter().map(Some)).map(|kind| {
            let (id, label) = match kind {
                Some(kind) => (format!("transition-{}", transition_value(kind)), transition_label(kind)),
                None => ("transition-none".to_owned(), t("agent.editing.transitions.none")),
            };

            chip(SharedString::from(id), label, false, p)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (all, place) = (this.all_joins, this.place);

                    this.store.update(cx, |store, cx| store.apply_transition(kind, place, all, None, cx));
                }))
                .into_any_element()
        });
        let chips: Vec<AnyElement> = choices.collect();

        div()
            .v_flex()
            .gap(px(12.))
            .child(super::widgets::segmented(
                "transition-place",
                places.iter().map(|(value, key)| (t(key), *value == place)).collect(),
                p,
                move |index, this, _, cx| {
                    this.place = places[index].0;
                    cx.notify();
                },
                cx,
            ))
            .when(place == TransitionPlace::Join, |column| {
                column.child(
                    div()
                        .id("all-joins")
                        .h_flex()
                        .h(px(32.))
                        .px_1()
                        .items_center()
                        .justify_between()
                        .t_caption()
                        .text_color(p.primary)
                        .cursor_pointer()
                        .child(t("agent.editing.applyAllJoins"))
                        .child(switch("all-joins-switch", all, p))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.all_joins = !this.all_joins;
                            cx.notify();
                        })),
                )
            })
            .child(div().grid().grid_cols(3).gap(px(8.)).children(chips))
    }

    fn basic_filters(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let choices = std::iter::once(None).chain(FILTER_PRESETS.into_iter().map(Some)).map(|preset| {
            let name = preset.unwrap_or("none");

            chip(SharedString::from(format!("filter-{name}")), t(&format!("agent.editing.filters.{name}")), false, p)
                .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.apply_filter(preset, cx))))
                .into_any_element()
        });
        let chips: Vec<AnyElement> = choices.collect();

        div().grid().grid_cols(3).gap(px(8.)).children(chips)
    }

    fn edit_fx(&mut self, key: &str, tag: &str, cx: &mut Context<Self>, change: impl Fn(&mut Fx)) {
        self.edit_item(key, &format!("{tag}:{key}"), cx, |item| edit_fx(item, &change));
    }

    /// 效果包的各项参数
    fn param_fields(
        &self,
        id: &str,
        effect: &Effect,
        pack: &Pack,
        apply: ParamApply,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut fields = Vec::new();

        for param in &pack.params {
            let value = param_value(effect, param);
            let label = label_of("params", &param.label);
            let id = format!("{id}-{}", param.key);
            let name = param.key.clone();
            let apply = apply.clone();

            fields.push(match &param.control {
                Control::Slider { min, max, step } => {
                    let step = if *step > 0.0 { *step } else { (max - min) / 200.0 };
                    let slider = self.slider(
                        &id,
                        value,
                        *min,
                        *max,
                        step,
                        shown(value, step, &param.unit),
                        p,
                        move |this, value, cx| apply(this, &name, value, cx),
                        cx,
                    );

                    field(label, None, slider, p).into_any_element()
                }
                Control::Choice(choices) => {
                    let options = choices.iter().map(|(label, value)| (label_of("options", label), value.to_string())).collect();
                    let select = self.select_field(
                        &id,
                        options,
                        value.to_string(),
                        p,
                        move |this, picked, cx| {
                            if let Ok(value) = picked.parse() {
                                apply(this, &name, value, cx);
                            }
                        },
                        cx,
                    );

                    field(label, None, select, p).into_any_element()
                }
                Control::Switch => {
                    self.switch_row(&id, label, value >= 0.5, p, move |this, on, cx| apply(this, &name, f64::from(u8::from(on)), cx), cx)
                }
                Control::Color => {
                    let packed = value as u32;
                    let swatches = self.swatches(&id, Some(format!("#{:06x}", packed >> 8)), false, p, cx, move |this, color, cx| {
                        let picked = color.and_then(|color| u32::from_str_radix(color.trim_start_matches('#').get(..6)?, 16).ok());

                        if let Some(rgb) = picked {
                            apply(this, &name, f64::from(rgb << 8 | 0xff), cx);
                        }
                    });

                    field(label, None, swatches, p).into_any_element()
                }
            });
        }

        fields
    }

    /// 一行开关
    pub(super) fn switch_row(
        &self,
        id: &str,
        label: String,
        on: bool,
        p: Palette,
        apply: impl Fn(&mut EditingStage, bool, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toggle = switch(SharedString::from(format!("{id}-switch")), on, p);

        div()
            .id(SharedString::from(id.to_owned()))
            .cursor_pointer()
            .child(field(label, None, div().h_flex().child(toggle), p))
            .on_click(cx.listener(move |this, _, _, cx| apply(this, !on, cx)))
            .into_any_element()
    }

    /// 片段上的效果包：逐个列出，可停用、移除与调整参数
    pub(super) fn pack_section(&self, item: &Item, kind: PackKind, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let effects = &item.fx.as_ref()?.effects;
        let mut children = Vec::new();

        for effect in effects {
            let Some(pack) = pack(&effect.id).filter(|pack| pack.kind == kind) else { continue };
            let (key, id) = (item.key.clone(), effect.id.clone());
            let row = {
                let (switch_key, switch_id) = (key.clone(), id.clone());
                let (remove_key, remove_id) = (key.clone(), id.clone());

                div()
                    .h_flex()
                    .h(px(32.))
                    .gap_2()
                    .items_center()
                    .t_caption_strong()
                    .text_color(if effect.off { p.tertiary } else { p.primary })
                    .child(div().flex_1().min_w_0().truncate().child(pack_name(pack)))
                    .child(switch(SharedString::from(format!("pack-on-{id}")), !effect.off, p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.edit_fx(&switch_key, "packSwitch", cx, |fx| {
                                fx.effects.iter_mut().filter(|effect| effect.id == switch_id).for_each(|effect| effect.off = !effect.off);
                            });
                        },
                    )))
                    .child(
                        tool_button(SharedString::from(format!("pack-remove-{id}")), "trash", t("effects.remove"), None, false, false, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_fx(&remove_key, "packRemove", cx, |fx| fx.effects.retain(|effect| effect.id != remove_id));
                            })),
                    )
            };
            let mut group = div().v_flex().gap(px(8.)).child(row);

            if !effect.off {
                let apply: ParamApply = Rc::new(move |this, name, value, cx| {
                    this.edit_fx(&key, &format!("pack-{id}-{name}"), cx, |fx| {
                        for effect in fx.effects.iter_mut().filter(|effect| effect.id == id) {
                            effect.params.insert(name.to_owned(), value);
                        }
                    });
                });

                group = group.children(self.param_fields(&effect.id, effect, pack, apply, p, cx));
            }

            children.push(group.into_any_element());
        }

        if children.is_empty() {
            return None;
        }

        let key = item.key.clone();
        let reset = reset_button("reset-packs", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
            this.edit_fx(&key, "packReset", cx, |fx| {
                fx.effects.retain(|effect| shotpoet_engine::pack(&effect.id).is_none_or(|pack| pack.kind != kind));
            });
        }));

        Some(self.group("packs", t("effects.title"), vec![reset.into_any_element()], children, p, cx).into_any_element())
    }

    /// 接缝转场包的参数
    pub(super) fn join_fields(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(effect) = shotpoet_editor::transition_pack(item) else { return Vec::new() };
        let Some(pack) = pack(&effect.id) else { return Vec::new() };
        let key = item.key.clone();
        let apply: ParamApply = Rc::new(move |this, name, value, cx| {
            this.edit_fx(&key, &format!("join-{name}"), cx, |fx| {
                if let Some(effect) = &mut fx.transition {
                    effect.params.insert(name.to_owned(), value);
                }
            });
        });

        self.param_fields("join", effect, pack, apply, p, cx)
    }

    /// 混合模式，主轨片段固定为正常
    pub(super) fn blend_field(&self, item: &Item, main: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if main {
            let fixed = drop_button("blend-main", t("effects.blends.normal"), true, p)
                .cursor_default()
                .opacity(0.48)
                .tip(t("desktop.cut.blendMain"));

            return field(t("effects.blend"), None, div().h_flex().child(fixed), p).into_any_element();
        }

        let options = std::iter::once("normal").chain(BLENDS).map(|name| (t(&format!("effects.blends.{name}")), name.to_owned())).collect();
        let current = item.fx.as_ref().and_then(|fx| fx.blend.clone()).unwrap_or_else(|| "normal".to_owned());
        let key = item.key.clone();
        let select = self.select_field(
            "blend",
            options,
            current,
            p,
            move |this, value, cx| {
                this.edit_fx(&key, "blend", cx, |fx| fx.blend = (value != "normal").then(|| value.to_owned()));
            },
            cx,
        );

        field(t("effects.blend"), None, select, p).into_any_element()
    }

    /// 变速曲线的预设
    pub(super) fn curve_field(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let label = |name: &str| (t(&format!("effects.curves.{name}")), name.to_owned());
        let current = curve_of(item).map_or("none", |curve| curve.preset_name().unwrap_or("custom"));
        let mut options: Vec<(String, String)> =
            std::iter::once("none").chain(CURVE_PRESETS.iter().map(|(name, _)| *name)).map(label).collect();

        // 分割后的曲线不再是预设
        if current == "custom" {
            options.push(label("custom"));
        }

        let key = item.key.clone();
        let select = self.select_field(
            "curve",
            options,
            current.to_owned(),
            p,
            move |this, value, cx| {
                if value != "custom" {
                    this.edit_fx(&key, "curve", cx, |fx| fx.curve = Curve::preset(value));
                }
            },
            cx,
        );

        field(t("effects.curve"), None, select, p).into_any_element()
    }

    /// 蒙版：形状与它的位置、大小、角度、羽化
    pub(super) fn mask_section(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mask = item.fx.as_ref().and_then(|fx| fx.mask.clone());
        let options =
            std::iter::once("none").chain(MASK_SHAPES).map(|name| (t(&format!("effects.shapes.{name}")), name.to_owned())).collect();
        let key = item.key.clone();
        let shape = self.select_field(
            "mask",
            options,
            mask.as_ref().map_or_else(|| "none".to_owned(), |mask| mask.shape.clone()),
            p,
            move |this, value, cx| {
                this.edit_fx(&key, "mask", cx, |fx| {
                    fx.mask = match fx.mask.take() {
                        _ if value == "none" => None,
                        Some(mask) => Some(Mask { shape: value.to_owned(), ..mask }),
                        None => Some(Mask::new(value)),
                    };
                });
            },
            cx,
        );
        let mut children = vec![field(t("desktop.cut.shape"), None, shape, p).into_any_element()];

        if let Some(mask) = mask {
            type Get = fn(&mut Mask) -> &mut f64;
            // 名称、文案、最小值、最大值、按百分比显示、取值
            let mut rows: Vec<(&str, &str, f64, f64, bool, Get)> = vec![
                ("x", "agent.editing.positionX", -0.5, 0.5, true, |mask| &mut mask.x),
                ("y", "agent.editing.positionY", -0.5, 0.5, true, |mask| &mut mask.y),
            ];

            if !matches!(mask.shape.as_str(), "linear" | "mirror") {
                rows.push(("width", "effects.width", 0.05, 2.0, true, |mask| &mut mask.width));
            }

            if mask.shape != "linear" {
                rows.push(("height", "effects.height", 0.05, 2.0, true, |mask| &mut mask.height));
            }

            if mask.shape == "rectangle" {
                rows.push(("round", "effects.round", 0.0, 1.0, true, |mask| &mut mask.round));
            }

            rows.push(("rotation", "agent.editing.rotation", -180.0, 180.0, false, |mask| &mut mask.rotation));
            rows.push(("feather", "effects.feather", 0.0, 1.0, true, |mask| &mut mask.feather));

            for (name, label, min, max, share, get) in rows {
                let key = item.key.clone();
                let value = *get(&mut mask.clone());
                let id = format!("mask-{name}");
                let apply = move |this: &mut Self, value: f64, cx: &mut Context<Self>| {
                    this.edit_fx(&key, &format!("mask-{name}"), cx, |fx| {
                        if let Some(mask) = &mut fx.mask {
                            *get(mask) = value;
                        }
                    });
                };
                let slider = if share {
                    self.share_slider(&id, value, min, max, 0.01, percent(value), p, apply, cx)
                } else {
                    self.slider(&id, value, min, max, 1.0, shown(value, 1.0, "°"), p, apply, cx)
                };

                children.push(field(t(label), None, slider, p).into_any_element());
            }

            let key = item.key.clone();

            children.push(self.switch_row(
                "mask-invert",
                t("effects.invert"),
                mask.invert,
                p,
                move |this, on, cx| {
                    this.edit_fx(&key, "maskInvert", cx, |fx| {
                        if let Some(mask) = &mut fx.mask {
                            mask.invert = on;
                        }
                    });
                },
                cx,
            ));
        }

        self.group("mask", t("effects.mask"), Vec::new(), children, p, cx).into_any_element()
    }

    /// 抠像：保留的主体与边缘羽化
    pub(super) fn cutout_section(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let cutout = item.fx.as_ref().and_then(|fx| fx.cutout.clone());
        let options = std::iter::once("none").chain(CUTOUT_SUBJECTS).map(|name| (t(&format!("effects.subjects.{name}")), name.to_owned()));
        let key = item.key.clone();
        let select = self.select_field(
            "cutout",
            options.collect(),
            cutout.as_ref().map_or_else(|| "none".to_owned(), |cutout| cutout.subject.clone()),
            p,
            move |this, value, cx| {
                this.edit_fx(&key, "cutout", cx, |fx| {
                    let feather = fx.cutout.as_ref().map_or(0.0, |cutout| cutout.feather);

                    fx.cutout = (value != "none").then(|| Cutout { subject: value.to_owned(), feather });
                });
            },
            cx,
        );
        let mut children = vec![field(t("effects.subject"), None, select, p).into_any_element()];

        if let Some(cutout) = cutout {
            let key = item.key.clone();
            let slider = self.share_slider(
                "cutout-feather",
                cutout.feather,
                0.0,
                0.05,
                0.001,
                format!("{} %", (cutout.feather * 1000.0).round() / 10.0),
                p,
                move |this, value, cx| {
                    this.edit_fx(&key, "cutoutFeather", cx, |fx| {
                        if let Some(cutout) = &mut fx.cutout {
                            cutout.feather = value;
                        }
                    });
                },
                cx,
            );

            children.push(field(t("effects.feather"), None, slider, p).into_any_element());
            children.extend(self.analysis_row("cutout", p, cx));
        } else {
            let [person, object] = shotpoet_engine::model_sizes().map(|bytes| format!("{:.0} MB", bytes as f64 / 1e6));
            let note = t_with("effects.models", &[("person", person), ("object", object)]);

            children.push(div().t_caption().text_color(p.tertiary).child(note).into_any_element());
        }

        self.group("cutout", t("effects.cutout"), Vec::new(), children, p, cx).into_any_element()
    }

    /// 防抖：开关、平滑程度与最大放大
    pub(super) fn stabilize_section(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let stabilize = item.fx.as_ref().and_then(|fx| fx.stabilize.clone());
        let key = item.key.clone();
        let toggle = switch("stabilize", stabilize.is_some(), p).on_click(cx.listener(move |this, _, _, cx| {
            this.edit_fx(&key, "stabilize", cx, |fx| fx.stabilize = if fx.stabilize.is_some() { None } else { Some(Stabilize::default()) });
        }));
        let mut children = Vec::new();

        if let Some(stabilize) = stabilize {
            type Get = fn(&mut Stabilize) -> &mut f64;
            let rows: [(&str, &str, f64, f64, f64, Get); 2] = [
                ("strength", "effects.smoothness", stabilize.strength, 0.0, 1.0, |stabilize| &mut stabilize.strength),
                ("zoom", "effects.maxZoom", stabilize.zoom, 1.0, 2.0, |stabilize| &mut stabilize.zoom),
            ];

            for (name, label, value, min, max, get) in rows {
                let key = item.key.clone();
                let slider = self.share_slider(
                    &format!("stabilize-{name}"),
                    value,
                    min,
                    max,
                    0.01,
                    percent(value),
                    p,
                    move |this, value, cx| {
                        this.edit_fx(&key, &format!("stabilize-{name}"), cx, |fx| {
                            if let Some(stabilize) = &mut fx.stabilize {
                                *get(stabilize) = value;
                            }
                        });
                    },
                    cx,
                );

                children.push(field(t(label), None, slider, p).into_any_element());
            }

            children.extend(self.analysis_row("stabilize", p, cx));
        }

        let trail = vec![div().h(px(32.)).pr(px(6.)).flex().items_center().child(toggle).into_any_element()];

        self.group("stabilize", t("effects.stabilize"), trail, children, p, cx).into_any_element()
    }

    /// 分析的进度，失败时带原因与重试
    fn analysis_row(&self, id: &str, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = div().t_caption().text_color(p.secondary);
        let share = |key: &str, share: f64| t_with(key, &[("percent", percent(share))]);

        Some(match self.store.read(cx).export.analysis.as_ref()? {
            Analysis::Running(Step::Fetching(done)) => row.child(share("effects.fetching", *done)).into_any_element(),
            Analysis::Running(Step::Analysing(done)) => row.child(share("effects.analysing", *done)).into_any_element(),
            Analysis::Failed(reason) => row
                .v_flex()
                .gap_1()
                .items_start()
                .child(div().text_color(p.warning).child(t_with("effects.failed", &[("reason", reason.clone())])))
                .child(
                    soft_button(SharedString::from(format!("retry-{id}")), None, t("effects.retry"), true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(PreviewEvent::Analyse)))),
                )
                .into_any_element(),
        })
    }
}

/// 效果包只在桌面客户端显示与导出
fn note(p: Palette) -> Div {
    div().w_full().t_caption().text_color(p.tertiary).child(t("effects.desktopOnly"))
}
