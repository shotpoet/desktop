//! 片段属性：按选中片段的类型分页列出可调的参数（画面、音频、变速、动画、调节），文字片段为文本、画面与动画

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{
    ColorField, CropSide, Effect, FILTER_PRESETS, Item, KeyframeProp, Layout, PACK_BASE, SourceKind, TEXT_COLORS, TEXT_MOTIONS,
    TEXT_OUT_MOTIONS, TRANSITION_KINDS, TextAnimation, TextStyle, Timeline, Track, TrackKind, Transform, Transition, TransitionKind,
    edge_transition_kinds, find_item, has_keyframes, keyframe_at, overlay_transition_kinds, remove_keyframe, set_keyframe, set_value,
    value_at,
};
use shotpoet_engine::{PackKind, packs};

use super::color::{ColorCallback, ColorPick, color_wheel};
use super::panels::parse_color;
use super::timeline::{diamond, transition_label, transition_value};
use super::widgets::{Number, SliderTarget, Tip as _, chip, field, inset_ring, reset_button, segmented, soft_button, tabs, tool_button};
use super::{EditingStage, Look, Menu, PropTab, panel};
use crate::i18n::{t, t_with};
use crate::theme::{Palette, Typography};
use crate::ui::icon;
use crate::ui::motion::page;

const MIN_LENGTH: f64 = 0.5;
const MAX_TRANSITION: f64 = 2.0;
/// 参数面板的宽度
pub(super) const WIDTH: f32 = 292.;

/// 一组里共用关键帧按钮的参数
const PLACE_PROPS: &[KeyframeProp] = &[KeyframeProp::Scale, KeyframeProp::X, KeyframeProp::Y, KeyframeProp::Rotation];
const BLEND_PROPS: &[KeyframeProp] = &[KeyframeProp::Opacity];
const SOUND_PROPS: &[KeyframeProp] = &[KeyframeProp::Volume];

fn percent(value: f64) -> String {
    format!("{} %", value.round() as i64)
}

fn seconds(value: f64) -> String {
    format!("{value:.1} s")
}

fn signed(value: f64) -> String {
    let rounded = value.round() as i64;

    if rounded > 0 { format!("+{rounded}") } else { rounded.to_string() }
}

fn degrees(value: f64) -> String {
    format!("{value:.1}°")
}

fn transition_kind_of(value: &str) -> Option<TransitionKind> {
    TRANSITION_KINDS.into_iter().find(|kind| transition_value(*kind) == value)
}

/// 选中片段在播放头处的状态
#[derive(Clone, Copy)]
struct At {
    /// 播放头在片段里的时间
    local: f64,
    /// 播放头落在片段范围内
    inside: bool,
    length: f64,
}

/// 滑杆的取值范围与步长
type Range = (f64, f64, f64);

impl EditingStage {
    /// 右侧的参数面板：选中一个片段时为片段属性，没有选中时为草稿参数
    pub(super) fn render_inspector(
        &mut self,
        p: Palette,
        timeline: &Timeline,
        layout: &Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.store.read(cx).editing.selected.clone();
        let frame = panel(p).w(px(WIDTH)).h_full().flex_none().rounded(px(16.)).v_flex();
        let found = if selected.len() == 1 { find_item(timeline, &selected[0]) } else { None };

        if selected.len() > 1 {
            let label = t_with("agent.editing.multiSelected", &[("count", selected.len().to_string())]);
            let text = div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_center()
                .t_caption()
                .text_color(p.tertiary)
                .child(label);

            return frame.child(page("prop-multiple", text)).into_any_element();
        }

        let Some((track_index, item)) = found else {
            let draft = self.render_draft(p, timeline, layout, cx);

            return frame.child(page("prop-draft", draft)).into_any_element();
        };

        self.drafting = false;

        let track = timeline.tracks[track_index].clone();
        let item = item.clone();
        let store = self.store.read(cx);
        let source = store.sources.get(&item.key).cloned();
        let playhead = store.editing.playhead;
        let place = layout.placements.get(&item.key).copied();
        let length = place.map_or(0.0, |place| place.length);
        let start = place.map_or(0.0, |place| place.start);
        let at = At {
            local: (playhead - start).clamp(0.0, length),
            inside: place.is_some_and(|place| playhead >= place.start && playhead <= place.start + place.length),
            length,
        };
        let image = source.as_ref().is_some_and(|source| source.kind == SourceKind::Image);
        let timed = source.as_ref().is_some_and(|source| source.kind != SourceKind::Image);
        let pages: Vec<(PropTab, &str)> = match track.kind {
            TrackKind::Text => vec![(PropTab::Text, "text"), (PropTab::Picture, "picture"), (PropTab::Motion, "motion")],
            TrackKind::Audio => vec![(PropTab::Audio, "audio"), (PropTab::Speed, "speed")],
            TrackKind::Video if timed => vec![
                (PropTab::Picture, "picture"),
                (PropTab::Audio, "audio"),
                (PropTab::Speed, "speed"),
                (PropTab::Motion, "motion"),
                (PropTab::Adjust, "adjust"),
            ],
            TrackKind::Video => vec![(PropTab::Picture, "picture"), (PropTab::Motion, "motion"), (PropTab::Adjust, "adjust")],
        };
        let text = track.kind == TrackKind::Text;

        if text {
            self.sync_text_input(&item, window, cx);
        }

        let index = pages.iter().position(|(tab, _)| *tab == self.prop).unwrap_or(0);
        let prop = pages[index].0;
        let labels = pages.iter().map(|(_, key)| t(&format!("desktop.cut.props.{key}"))).collect();
        let order: Vec<PropTab> = pages.iter().map(|(tab, _)| *tab).collect();
        let groups = match prop {
            PropTab::Text => self.text_groups(&item, p, cx),
            PropTab::Picture if text => vec![self.placement_group(&item, p, cx)],
            PropTab::Picture => self.picture_groups(&track, &item, image, at, p, cx),
            PropTab::Audio => self.sound_groups(&track, &item, at, p, cx),
            PropTab::Speed => self.speed_groups(&item, at, p, cx),
            PropTab::Motion if text => self.text_motion_groups(&item, at, p, cx),
            PropTab::Motion => self.motion_groups(timeline, &track, &item, image, at, p, cx),
            PropTab::Adjust => self.adjust_groups(&item, p, cx),
        };
        let look = (prop == PropTab::Picture && !text).then(|| {
            let looks = [(Look::Basic, "desktop.cut.basic"), (Look::Mask, "effects.mask"), (Look::Cutout, "effects.cutout")];
            let current = self.look;

            div().flex_none().px(px(11.)).pt(px(12.)).mb(px(-4.)).child(segmented(
                "look",
                looks.iter().map(|(value, key)| (t(key), *value == current)).collect(),
                p,
                move |index, this, _, cx| {
                    this.look = looks[index].0;
                    this.inspector_scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                },
                cx,
            ))
        });
        let scene = SharedString::from(format!("prop-{}-{}-{}", item.key, prop as usize, self.look as usize));
        let body = div().v_flex().size_full().children(look).child(
            div().id("inspector-scroll").track_scroll(&self.inspector_scroll).flex_1().min_h_0().overflow_y_scroll().children(
                groups
                    .into_iter()
                    .enumerate()
                    .map(|(index, group)| div().w_full().when(index > 0, |group| group.border_t_1().border_color(p.border)).child(group)),
            ),
        );

        frame
            .child(tabs("prop-tabs", labels, index, cx, move |index, this, _| {
                this.prop = order[index];
                this.inspector_scroll.set_offset(point(px(0.), px(0.)));
            }))
            .child(div().flex_1().min_h_0().child(page(scene, body)))
            .into_any_element()
    }

    // —— 分组标题右侧的按钮 ——

    fn reset(
        &self,
        id: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        reset_button(id, t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| run(this, cx))).into_any_element()
    }

    /// 关键帧按钮：在播放头处给这一组参数加上或删掉关键帧，播放头处有关键帧时为实心菱形
    fn keyframe(
        &self,
        id: &'static str,
        item: &Item,
        props: &'static [KeyframeProp],
        at: At,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let existing = props.iter().any(|prop| keyframe_at(item, *prop, at.local).is_some());
        let any = props.iter().any(|prop| has_keyframes(item, *prop));
        let color = if any { p.accent } else { p.primary };
        let key = item.key.clone();

        div()
            .id(id)
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .map(|button| if existing { button.child(diamond(color, color, 9.)) } else { button.child(icon("keyframe-add", 20, color)) })
            .tip(t(if existing { "agent.editing.removeKeyframe" } else { "agent.editing.addKeyframe" }))
            .when(!at.inside, |button| button.opacity(0.4))
            .when(at.inside, |button| {
                button
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover))
                    .active(move |style| style.bg(p.surface_pressed))
                    .on_click(cx.listener(move |this, _, _, cx| this.keyframe_toggle(&key, props, cx)))
            })
            .into_any_element()
    }

    fn keyframe_toggle(&mut self, key: &str, props: &'static [KeyframeProp], cx: &mut Context<Self>) {
        let local = self.local_time(key, cx);

        self.edit_item(key, &format!("keyframe:{key}"), cx, move |item| {
            let existing = props.iter().any(|prop| keyframe_at(item, *prop, local).is_some());

            props.iter().fold(item.clone(), |item, prop| {
                if existing {
                    remove_keyframe(&item, *prop, local)
                } else {
                    set_keyframe(&item, *prop, local, value_at(&item, *prop, local))
                }
            })
        });
    }

    /// 播放头在片段里的时间
    fn local_time(&self, key: &str, cx: &App) -> f64 {
        let (_, layout) = self.snapshot(cx);
        let playhead = self.store.read(cx).editing.playhead;

        layout.placements.get(key).map_or(0.0, |place| (playhead - place.start).clamp(0.0, place.length))
    }

    /// 有关键帧时改播放头处的关键帧，否则改片段本身的取值
    fn animate(&mut self, key: &str, prop: KeyframeProp, value: f64, cx: &mut Context<Self>) {
        let local = self.local_time(key, cx);

        self.edit_item(key, &format!("{}:{key}", prop.as_str()), cx, move |item| set_value(item, prop, local, value));
    }

    // —— 属性行 ——

    /// 一行滑杆
    #[allow(clippy::too_many_arguments)]
    fn slide(
        &self,
        id: &str,
        label: String,
        value: f64,
        (min, max, step): Range,
        shown: String,
        p: Palette,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut Self, f64, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        field(label, None, self.slider(id, value, min, max, step, shown, p, apply, cx), p).into_any_element()
    }

    /// 可设关键帧参数的滑杆，取值乘以 100 后显示
    #[allow(clippy::too_many_arguments)]
    fn slide_prop(
        &self,
        item: &Item,
        prop: KeyframeProp,
        id: &'static str,
        label: String,
        range: Range,
        at: At,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = item.key.clone();
        let value = (value_at(item, prop, at.local) * 100.).round();

        self.slide(id, label, value, range, percent(value), p, cx, move |this, value, cx| this.animate(&key, prop, value / 100., cx))
    }

    /// 可设关键帧参数的数值框，取值乘以 `scale` 后显示
    #[allow(clippy::too_many_arguments)]
    fn number_prop(
        &self,
        item: &Item,
        prop: KeyframeProp,
        prefix: Option<&'static str>,
        scale: f64,
        limit: f64,
        format: fn(f64) -> String,
        at: At,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = item.key.clone();
        let value = value_at(item, prop, at.local) * scale;
        let target = SliderTarget {
            key: format!("slider:{}", prop.as_str()),
            min: -limit,
            max: limit,
            step: 1.,
            apply: Rc::new(move |this, value, cx| this.animate(&key, prop, value / scale, cx)),
        };

        self.number(target, value, Number { prefix, shown: format(value), factor: 1. }, p, cx)
    }

    /// 文字片段位置与大小里的一项
    fn edit_transform(&mut self, key: &str, tag: &str, cx: &mut Context<Self>, change: impl Fn(&mut Transform)) {
        self.edit_item(key, &format!("{tag}:{key}"), cx, |item| {
            let mut next = item.transform.unwrap_or(Transform::IDENTITY);

            change(&mut next);
            Item { transform: Some(next), ..item.clone() }
        });
    }

    fn edit_style(&mut self, key: &str, tag: &str, cx: &mut Context<Self>, change: impl Fn(&mut TextStyle)) {
        self.edit_item(key, &format!("{tag}:{key}"), cx, |item| {
            let mut next = shotpoet_editor::style_of(item);

            change(&mut next);
            Item { style: Some(next), ..item.clone() }
        });
    }

    fn pair(first: AnyElement, second: AnyElement) -> Div {
        div().h_flex().w_full().gap(px(8.)).child(div().flex_1().min_w_0().child(first)).child(div().flex_1().min_w_0().child(second))
    }

    // —— 画面 ——

    fn picture_groups(&self, track: &Track, item: &Item, image: bool, at: At, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.look {
            Look::Basic => {}
            Look::Mask => return vec![self.mask_section(item, p, cx)],
            Look::Cutout => return vec![self.cutout_section(item, p, cx)],
        }

        let key = item.key.clone();
        let transform = item.transform.unwrap_or(Transform::IDENTITY);
        let (width, height) = self.frame_size(cx).map_or((1920., 1080.), |(width, height)| (f64::from(width), f64::from(height)));
        let whole = |value: f64| format!("{}", value.round() as i64);

        // 位置与大小
        let reset = {
            let key = key.clone();
            self.reset("reset-place", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("reset:{key}"), cx, |item| {
                    let mut next = Item { transform: None, fit: None, ..item.clone() };

                    if let Some(frames) = &mut next.keyframes {
                        frames.retain(|name, _| !PLACE_PROPS.iter().any(|prop| prop.as_str() == name));
                    }

                    Item { keyframes: next.keyframes.take().filter(|frames| !frames.is_empty()), ..next }
                });
            })
        };
        let fit = {
            let key = key.clone();
            let cover = item.fit.as_deref() == Some("cover");

            segmented(
                "fit",
                vec![(t("agent.editing.fitContain"), !cover), (t("agent.editing.fitCover"), cover)],
                p,
                move |index, this, _, cx| {
                    let fit = if index == 0 { "contain" } else { "cover" };
                    this.edit_item(&key, &format!("fit:{key}"), cx, |item| Item { fit: Some(fit.to_owned()), ..item.clone() });
                },
                cx,
            )
        };
        let turn = {
            let key = key.clone();

            tool_button("turn", "spin-right", t("desktop.cut.turn"), None, false, false, p).on_click(cx.listener(move |this, _, _, cx| {
                let local = this.local_time(&key, cx);

                this.edit_item(&key, &format!("turn:{key}"), cx, |item| {
                    let turned = value_at(item, KeyframeProp::Rotation, local) + 90.;

                    set_value(item, KeyframeProp::Rotation, local, if turned > 180. { turned - 360. } else { turned })
                });
            }))
        };
        let flip = |id: &'static str, name: &'static str, label: String, active: bool, horizontal: bool, cx: &mut Context<Self>| {
            let key = key.clone();

            tool_button(id, name, label, None, active, false, p).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_item(&key, &format!("{id}:{key}"), cx, move |item| shotpoet_editor::toggle_flip(item, horizontal))
            }))
        };
        let flips = div()
            .h_flex()
            .gap(px(4.))
            .ml(px(-4.))
            .child(flip("flip-h", "mirror-horizontal", t("agent.editing.flipH"), transform.flip_x.unwrap_or(false), true, cx))
            .child(flip("flip-v", "mirror-vertical", t("agent.editing.flipV"), transform.flip_y.unwrap_or(false), false, cx));
        let position = Self::pair(
            self.number_prop(item, KeyframeProp::X, Some("X"), width, width, whole, at, p, cx),
            self.number_prop(item, KeyframeProp::Y, Some("Y"), height, height, whole, at, p, cx),
        );
        let rotation = self.number_prop(item, KeyframeProp::Rotation, None, 1., 180., degrees, at, p, cx);
        let rows = vec![
            self.slide_prop(item, KeyframeProp::Scale, "scale", t("agent.editing.scale"), (10., 400., 1.), at, p, cx),
            field(t("desktop.cut.position"), None, position, p).into_any_element(),
            field(t("agent.editing.rotation"), Some(turn.into_any_element()), rotation, p).into_any_element(),
            field(t("desktop.cut.flip"), None, flips, p).into_any_element(),
        ];
        let trail = vec![reset, self.keyframe("keyframe-place", item, PLACE_PROPS, at, p, cx)];
        let mut groups = vec![self.group("place", t("desktop.cut.place"), trail, rows, p, cx).into_any_element()];

        // 混合
        let reset = {
            let key = key.clone();
            self.reset("reset-blend", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("resetBlend:{key}"), cx, |item| {
                    let mut next = shotpoet_editor::edit_fx(&Item { opacity: None, ..item.clone() }, |fx| fx.blend = None);

                    if let Some(frames) = &mut next.keyframes {
                        frames.remove(KeyframeProp::Opacity.as_str());
                    }

                    Item { keyframes: next.keyframes.take().filter(|frames| !frames.is_empty()), ..next }
                });
            })
        };
        let opacity = self.slide_prop(item, KeyframeProp::Opacity, "opacity", t("agent.editing.opacity"), (0., 100., 1.), at, p, cx);
        let rows = vec![self.blend_field(item, track.is_main(), p, cx), opacity];
        let trail = vec![reset, self.keyframe("keyframe-blend", item, BLEND_PROPS, at, p, cx)];

        groups.push(self.group("blend", t("desktop.cut.blend"), trail, rows, p, cx).into_any_element());

        // 裁剪
        let crop = item.crop.unwrap_or(shotpoet_editor::Crop { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 });
        let reset = {
            let key = key.clone();
            self.reset("reset-crop", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("cropReset:{key}"), cx, |item| Item { crop: None, ..item.clone() });
            })
        };
        let sides = [
            ("left", CropSide::Left, crop.left),
            ("right", CropSide::Right, crop.right),
            ("top", CropSide::Top, crop.top),
            ("bottom", CropSide::Bottom, crop.bottom),
        ];
        let fit = field(t("desktop.cut.fit"), None, fit, p).into_any_element();
        let edges = sides.into_iter().map(|(name, side, current)| {
            let key = key.clone();
            let value = (current * 100.0).round();
            let label = t(&format!("agent.editing.cropSides.{name}"));

            self.slide(&format!("crop-{name}"), label, value, (0., 45., 1.), percent(value), p, cx, move |this, value, cx| {
                this.edit_item(&key, &format!("crop-{name}:{key}"), cx, |item| shotpoet_editor::set_crop(item, side, value));
            })
        });
        let rows = std::iter::once(fit).chain(edges).collect();

        groups.push(
            self.group("crop", t("agent.editing.crop"), vec![reset], rows, p, cx)
                .relative()
                .child(self.measure("group:crop"))
                .into_any_element(),
        );

        if !image {
            groups.push(self.stabilize_section(item, p, cx));
        }

        groups.extend(self.pack_section(item, PackKind::Effect, p, cx));
        groups
    }

    // —— 音频 ——

    fn sound_groups(&self, track: &Track, item: &Item, at: At, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key = item.key.clone();
        let muted = item.muted.unwrap_or(false);
        let reset = {
            let key = key.clone();
            self.reset("reset-audio", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("audioReset:{key}"), cx, shotpoet_editor::reset_audio);
            })
        };
        let mute = {
            let key = key.clone();
            self.switch_row(
                "mute",
                t("agent.editing.mute"),
                muted,
                p,
                move |this, on, cx| this.edit_item(&key, &format!("muted:{key}"), cx, move |item| shotpoet_editor::set_muted(item, on)),
                cx,
            )
        };
        let volume = self.slide_prop(item, KeyframeProp::Volume, "volume", t("agent.editing.volume"), (0., 200., 1.), at, p, cx);
        let mut rows = vec![volume];
        let limit = (at.length / 2.0).clamp(0.0, 5.0);

        if limit >= 0.1 {
            for (id, label, current, fade_in) in [
                ("fade-in", t("agent.editing.fadeIn"), item.fade_in.unwrap_or(0.0), true),
                ("fade-out", t("agent.editing.fadeOut"), item.fade_out.unwrap_or(0.0), false),
            ] {
                let key = key.clone();
                let value = current.min(limit);

                rows.push(self.slide(id, label, value, (0., limit, 0.1), seconds(value), p, cx, move |this, value, cx| {
                    this.edit_item(&key, &format!("{id}:{key}"), cx, |item| {
                        if fade_in { shotpoet_editor::set_fade_in(item, value) } else { shotpoet_editor::set_fade_out(item, value) }
                    });
                }));
            }
        }

        rows.push(mute);

        if track.kind == TrackKind::Video && !muted {
            let key = key.clone();

            rows.push(
                soft_button("detach", Some("music-note"), t("agent.editing.detachAudio"), true, p)
                    .w_full()
                    .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.detach_audio(&key, cx))))
                    .into_any_element(),
            );
        }

        let trail = vec![reset, self.keyframe("keyframe-sound", item, SOUND_PROPS, at, p, cx)];
        let mut groups = vec![self.group("sound", t("agent.editing.audio"), trail, rows, p, cx).into_any_element()];

        groups.extend(self.pack_section(item, PackKind::Audio, p, cx));
        groups
    }

    // —— 变速 ——

    fn speed_groups(&self, item: &Item, at: At, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key = item.key.clone();
        let current = item.speed.unwrap_or(1.0);
        let reset = {
            let key = key.clone();
            self.reset("reset-speed", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("speed:{key}"), cx, |item| {
                    shotpoet_editor::edit_fx(&Item { speed: None, ..item.clone() }, |fx| fx.curve = None)
                });
            })
        };
        let slider = {
            let key = key.clone();
            let shown = format!("{} ×", (current * 100.0).round() / 100.0);

            self.slide("speed", t("agent.editing.speed"), current, (0.25, 4., 0.05), shown, p, cx, move |this, value, cx| {
                this.edit_item(&key, &format!("speed:{key}"), cx, |item| shotpoet_editor::set_speed(item, value));
            })
        };
        let speeds = [0.5, 1.0, 1.5, 2.0];
        let presets = segmented(
            "speed-presets",
            speeds.iter().map(|value| (format!("{value}×"), (current - value).abs() < 1e-9)).collect(),
            p,
            move |index, this, _, cx| {
                this.edit_item(&key, &format!("speedPreset:{key}"), cx, |item| shotpoet_editor::set_speed(item, speeds[index]))
            },
            cx,
        );
        let rows = vec![slider, presets.into_any_element(), self.curve_field(item, p, cx), Self::length_row(at, p)];

        vec![self.group("speed", t("desktop.cut.props.speed"), vec![reset], rows, p, cx).into_any_element()]
    }

    fn length_row(at: At, p: Palette) -> AnyElement {
        let value = div().t_caption_strong().text_color(p.primary).child(format!("{:.2} s", at.length));

        field(t("desktop.cut.clipLength"), None, value, p).into_any_element()
    }

    /// 图片与文字片段的时长
    fn length_group(&self, item: &Item, at: At, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = item.key.clone();
        let value = (at.length * 10.0).round() / 10.0;
        let range = (MIN_LENGTH, 30f64.max(at.length.ceil()), 0.1);
        let row = self.slide("duration", t("desktop.cut.clipLength"), value, range, seconds(value), p, cx, move |this, value, cx| {
            this.edit_item(&key, &format!("duration:{key}"), cx, |item| Item { duration: Some(value), ..item.clone() });
        });

        self.group("length", t("agent.editing.durationTitle"), Vec::new(), vec![row], p, cx).into_any_element()
    }

    // —— 动画 ——

    #[allow(clippy::too_many_arguments)]
    fn motion_groups(
        &self,
        timeline: &Timeline,
        track: &Track,
        item: &Item,
        image: bool,
        at: At,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let key = item.key.clone();
        let index = track.items.iter().position(|entry| entry.key == key).unwrap_or(0);
        let main = track.is_main();
        let (first, last) = (index == 0, index + 1 == track.items.len());
        let reset = {
            let key = key.clone();
            self.reset("reset-transition", p, cx, move |this, cx| this.reset_transitions(&key, cx))
        };
        let mut rows = Vec::new();

        if main {
            if first {
                let target = TransitionTarget::Track(track.key.clone(), true);
                let label = t("agent.editing.places.intro");

                rows.push(self.transition_field("intro", label, edge_transition_kinds(), track.intro, None, target, p, cx));
            }

            if !last {
                let target = TransitionTarget::Item(key.clone(), TransitionSlot::Join);
                let pack = shotpoet_editor::transition_pack(item);

                rows.push(self.transition_field(
                    "join",
                    t("agent.editing.places.join"),
                    TRANSITION_KINDS.to_vec(),
                    item.transition,
                    pack,
                    target,
                    p,
                    cx,
                ));
                rows.extend(self.join_fields(item, p, cx));
            }

            if last {
                let target = TransitionTarget::Track(track.key.clone(), false);
                let label = t("agent.editing.places.outro");

                rows.push(self.transition_field("outro", label, edge_transition_kinds(), track.outro, None, target, p, cx));
            }
        } else {
            for (which, label, value, slot) in [
                ("enter", "agent.editing.animationIn", item.enter, TransitionSlot::Enter),
                ("exit", "agent.editing.animationOut", item.exit, TransitionSlot::Exit),
            ] {
                let target = TransitionTarget::Item(key.clone(), slot);

                rows.push(self.transition_field(which, t(label), overlay_transition_kinds(), value, None, target, p, cx));
            }
        }

        let _ = timeline;
        let title = t(if main { "agent.editing.transition" } else { "agent.editing.animation" });
        let mut groups = vec![self.group("transition", title, vec![reset], rows, p, cx).into_any_element()];

        if image {
            let zoom = ((item.zoom.unwrap_or(1.0) - 1.0) * 100.0).round();
            let row = self.slide("zoom-effect", t("agent.editing.scale"), zoom, (-30., 50., 1.), format!("{} %", signed(zoom)), p, cx, {
                move |this, value, cx| {
                    this.edit_item(&key, &format!("zoom:{key}"), cx, |item| shotpoet_editor::set_zoom(item, value));
                }
            });

            groups.push(self.group("ken-burns", t("agent.editing.kenBurns"), Vec::new(), vec![row], p, cx).into_any_element());
            groups.push(self.length_group(item, at, p, cx));
        }

        groups
    }

    /// 清除片段两端的转场
    fn reset_transitions(&mut self, key: &str, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            let mut timeline = store.current_timeline();
            let Some(track) = timeline.tracks.iter_mut().find(|track| track.items.iter().any(|item| item.key == key)) else { return };
            let main = track.is_main();

            if main && track.items.first().is_some_and(|item| item.key == key) {
                track.intro = None;
            }

            if main && track.items.last().is_some_and(|item| item.key == key) {
                track.outro = None;
            }

            for item in track.items.iter_mut().filter(|item| item.key == key) {
                if main {
                    item.transition = None;
                    *item = shotpoet_editor::set_transition_pack(item, None);
                } else {
                    item.enter = None;
                    item.exit = None;
                }
            }

            store.change(timeline, Some(format!("transitionReset:{key}")), cx);
        });
    }

    // —— 调节 ——

    fn adjust_groups(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key = item.key.clone();
        let color = item.color.clone().unwrap_or_default();
        let mut options = vec![(t("agent.editing.filters.none"), String::new())];

        options.extend(FILTER_PRESETS.iter().map(|preset| (t(&format!("agent.editing.filters.{preset}")), (*preset).to_owned())));

        let filter = {
            let key = key.clone();
            self.select_field(
                "filter",
                options,
                color.filter.clone().unwrap_or_default(),
                p,
                move |this, value, cx| {
                    this.edit_item(&key, &format!("filter:{key}"), cx, |item| {
                        shotpoet_editor::set_filter(item, (!value.is_empty()).then_some(value))
                    });
                },
                cx,
            )
        };
        let mut rows = vec![field(t("effects.tabs.filter"), None, filter, p).into_any_element()];

        if color.filter.is_some() {
            let key = key.clone();
            let value = (color.strength.unwrap_or(1.0) * 100.0).round();
            let label = t("agent.editing.filterStrength");

            rows.push(self.slide("filter-strength", label, value, (0., 100., 1.), percent(value), p, cx, move |this, value, cx| {
                this.edit_item(&key, &format!("strength:{key}"), cx, |item| shotpoet_editor::set_filter_strength(item, value));
            }));
        }

        let mut groups = vec![self.group("filter", t("effects.tabs.filter"), Vec::new(), rows, p, cx).into_any_element()];
        let reset = {
            let key = key.clone();
            self.reset("reset-color", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("colorReset:{key}"), cx, |item| Item { color: None, ..item.clone() });
            })
        };
        let rows = ColorField::ALL
            .into_iter()
            .map(|color_field| {
                let key = key.clone();
                let name = color_field.name();
                let value = (color_value(&color, color_field) * 100.0).round();
                let label = t(&format!("agent.editing.adjust.{name}"));

                self.slide(&format!("adjust-{name}"), label, value, (-100., 100., 1.), signed(value), p, cx, move |this, value, cx| {
                    this.edit_item(&key, &format!("{name}:{key}"), cx, |item| shotpoet_editor::set_color(item, color_field, value));
                })
            })
            .collect();

        groups.push(self.group("color", t("agent.editing.color"), vec![reset], rows, p, cx).into_any_element());
        groups.extend(self.pack_section(item, PackKind::Filter, p, cx));
        groups
    }

    /// 一处转场：类型下拉与时长（0.1 到 2 秒）
    #[allow(clippy::too_many_arguments)]
    fn transition_field(
        &self,
        which: &'static str,
        label: String,
        kinds: Vec<TransitionKind>,
        value: Option<Transition>,
        pack: Option<&Effect>,
        target: TransitionTarget,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut options = vec![(t("agent.editing.transitions.none"), String::new())];
        options.extend(kinds.iter().map(|kind| (transition_label(*kind), transition_value(*kind).to_owned())));

        // 接缝另可选用转场包
        if which == "join" {
            options.extend(
                packs()
                    .iter()
                    .filter(|pack| pack.kind == PackKind::Transition)
                    .map(|pack| (super::effects::pack_name(pack), pack.id.clone())),
            );
        }

        let pack = pack.map(|pack| pack.id.clone());
        let pick_target = target.clone();
        let select = self.select_field(
            &format!("transition-{which}"),
            options,
            pack.clone().or_else(|| value.map(|value| transition_value(value.kind).to_owned())).unwrap_or_default(),
            p,
            move |this, picked, cx| {
                let pack = shotpoet_engine::pack(picked).map(|pack| pack.id.as_str());
                let kind = if pack.is_some() { Some(PACK_BASE) } else { transition_kind_of(picked) };
                let transition = kind.map(|kind| Transition { kind, duration: value.map_or(0.5, |value| value.duration) });

                this.set_transition(&pick_target, transition, pack, &format!("transitionKind-{which}"), cx);
            },
            cx,
        );

        let mut content = div().v_flex().gap(px(8.)).child(select);

        if let Some(current) = value {
            let slider_target = target.clone();

            content = content.child(self.slider(
                &format!("transition-duration-{which}"),
                current.duration,
                0.1,
                MAX_TRANSITION,
                0.1,
                seconds(current.duration),
                p,
                move |this, duration, cx| {
                    this.set_transition(
                        &slider_target,
                        Some(Transition { duration, ..current }),
                        pack.as_deref(),
                        &format!("transitionDuration-{which}"),
                        cx,
                    );
                },
                cx,
            ));
        }

        field(label, None, content, p).relative().child(self.measure(&format!("transition:{which}"))).into_any_element()
    }

    fn set_transition(
        &mut self,
        target: &TransitionTarget,
        transition: Option<Transition>,
        pack: Option<&str>,
        tag: &str,
        cx: &mut Context<Self>,
    ) {
        let target = target.clone();
        let tag = tag.to_owned();

        self.store.update(cx, |store, cx| {
            let mut timeline = store.current_timeline();

            match &target {
                TransitionTarget::Track(key, intro) => {
                    if let Some(track) = timeline.tracks.iter_mut().find(|track| &track.key == key) {
                        if *intro { track.intro = transition } else { track.outro = transition }
                    }
                }
                TransitionTarget::Item(key, slot) => {
                    for item in timeline.tracks.iter_mut().flat_map(|track| track.items.iter_mut()).filter(|item| &item.key == key) {
                        match slot {
                            TransitionSlot::Join => {
                                let kept =
                                    item.fx.as_ref().and_then(|fx| fx.transition.clone()).filter(|effect| Some(effect.id.as_str()) == pack);
                                let effect = kept.or_else(|| pack.map(|id| Effect { id: id.to_owned(), ..Default::default() }));

                                item.transition = transition;
                                *item = shotpoet_editor::set_transition_pack(item, effect);
                            }
                            TransitionSlot::Enter => item.enter = transition,
                            TransitionSlot::Exit => item.exit = transition,
                        }
                    }
                }
            }

            store.change(timeline, Some(tag), cx);
        });
    }

    // —— 文字片段 ——

    /// 文字输入框换成选中的文字片段的内容
    fn sync_text_input(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_for.as_deref() != Some(item.key.as_str()) {
            self.text_for = Some(item.key.clone());

            let text = item.text.clone().unwrap_or_default();

            self.text_input.update(cx, |input, cx| input.set_value(text, window, cx));
        }

        if std::mem::take(&mut self.focus_text) {
            self.prop = PropTab::Text;
            self.text_input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn text_groups(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let style: TextStyle = shotpoet_editor::style_of(item);
        let key = item.key.clone();
        let mut rows: Vec<AnyElement> = vec![
            div()
                .w_full()
                .rounded(px(8.))
                .bg(p.background)
                .child(Textarea::new(&self.text_input).appearance(false).bordered(false).h(px(80.)))
                .into_any_element(),
        ];

        // 字体与字号
        let fonts = ["sans", "serif", "rounded", "mono"];
        let font_key = key.clone();
        let options = fonts.iter().map(|font| (t(&format!("agent.editing.fonts.{font}")), (*font).to_owned())).collect();
        let font = self.select_field(
            "font",
            options,
            style.font.clone(),
            p,
            move |this, value, cx| this.edit_style(&font_key, "font", cx, |style| style.font = value.to_owned()),
            cx,
        );

        rows.push(field(t("desktop.cut.font"), None, font, p).into_any_element());

        let size_key = key.clone();
        let size = (style.size * 1000.0).round() / 10.0;

        rows.push(self.slide(
            "font-size",
            t("agent.editing.fontSize"),
            size,
            (1.5, 15., 0.1),
            format!("{size:.1} %"),
            p,
            cx,
            move |this, value, cx| this.edit_style(&size_key, "size", cx, |style| style.size = value / 100.0),
        ));

        // 粗体、斜体与对齐
        let (bold_key, italic_key, align_key) = (key.clone(), key.clone(), key.clone());
        let weights = div()
            .h_flex()
            .gap(px(8.))
            .child(chip("bold", style.weight == 700, p).child(t("agent.editing.bold")).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_style(&bold_key, "weight", cx, |style| style.weight = if style.weight == 700 { 400 } else { 700 });
            })))
            .child(chip("italic", style.italic.unwrap_or(false), p).child(t("agent.editing.italic")).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.edit_style(&italic_key, "italic", cx, |style| style.italic = (!style.italic.unwrap_or(false)).then_some(true));
                },
            )));
        let aligns = ["left", "center", "right"];
        let align = segmented(
            "align",
            aligns.iter().map(|align| (t(&format!("agent.editing.aligns.{align}")), style.align == *align)).collect(),
            p,
            move |index, this, _, cx| this.edit_style(&align_key, "align", cx, |style| style.align = aligns[index].to_owned()),
            cx,
        );

        rows.push(field(t("desktop.cut.weight"), None, weights, p).into_any_element());
        rows.push(field(t("desktop.cut.align"), None, align, p).into_any_element());

        // 行距与文字框宽度
        let (line_key, width_key) = (key.clone(), key.clone());
        let width = (style.width * 100.0).round();

        rows.push(self.slide(
            "line-height",
            t("agent.editing.lineHeight"),
            style.line_height,
            (0.8, 2.4, 0.05),
            format!("{:.2}", style.line_height),
            p,
            cx,
            move |this, value, cx| this.edit_style(&line_key, "lineHeight", cx, |style| style.line_height = value),
        ));
        rows.push(self.slide(
            "box-width",
            t("desktop.cut.boxWidth"),
            width,
            (10., 100., 1.),
            percent(width),
            p,
            cx,
            move |this, value, cx| this.edit_style(&width_key, "width", cx, |style| style.width = value / 100.0),
        ));

        let mut groups = vec![self.group("text", t("agent.editing.textTitle"), Vec::new(), rows, p, cx).into_any_element()];

        // 颜色、描边、背景与阴影
        let (color_key, stroke_key, line_color_key, back_key, shadow_key) =
            (key.clone(), key.clone(), key.clone(), key.clone(), key.clone());
        let stroke = (style.stroke.unwrap_or(0.0) * 100.0).round();
        let color = self.swatches("text-color", Some(style.color.clone()), false, p, cx, move |this, color, cx| {
            this.edit_style(&color_key, "color", cx, |style| style.color = color.clone().unwrap_or_else(|| "#ffffff".to_owned()));
        });
        let mut rows = vec![
            field(t("agent.editing.textColor"), None, color, p).into_any_element(),
            self.slide("stroke", t("agent.editing.stroke"), stroke, (0., 30., 1.), percent(stroke), p, cx, move |this, value, cx| {
                this.edit_style(&stroke_key, "stroke", cx, |style| style.stroke = Some(value / 100.0))
            }),
        ];

        if stroke > 0.0 {
            let swatches = self.swatches("stroke-color", style.stroke_color.clone(), false, p, cx, move |this, color, cx| {
                this.edit_style(&line_color_key, "strokeColor", cx, |style| {
                    style.stroke_color = Some(color.clone().unwrap_or_else(|| "#000000".to_owned()));
                });
            });

            rows.push(field(String::new(), None, swatches, p).into_any_element());
        }

        let background = self.swatches("background", style.background.clone(), true, p, cx, move |this, color, cx| {
            this.edit_style(&back_key, "background", cx, |style| style.background = color.clone());
        });

        rows.push(field(t("agent.editing.background"), None, background, p).into_any_element());
        rows.push(self.switch_row(
            "shadow",
            t("agent.editing.shadow"),
            style.shadow.unwrap_or(false),
            p,
            move |this, on, cx| this.edit_style(&shadow_key, "shadow", cx, |style| style.shadow = Some(on)),
            cx,
        ));

        if item.subtitle.unwrap_or(false) {
            let source = item.clone();

            rows.push(
                soft_button("apply-all-subtitles", None, t("agent.editing.applyAllSubtitles"), true, p)
                    .w_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |store, cx| {
                            let next = shotpoet_editor::apply_to_all_subtitles(&store.current_timeline(), &source);
                            store.change(next, None, cx);
                        });
                    }))
                    .into_any_element(),
            );
        }

        groups.push(self.group("text-style", t("desktop.cut.textStyle"), Vec::new(), rows, p, cx).into_any_element());
        groups
    }

    /// 文字的位置、大小与角度
    fn placement_group(&self, item: &Item, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        type Set = fn(&mut Transform, f64);

        let key = item.key.clone();
        let transform = item.transform.unwrap_or(Transform::IDENTITY);
        let (width, height) = self.frame_size(cx).map_or((1920., 1080.), |(width, height)| (f64::from(width), f64::from(height)));
        let reset = {
            let key = key.clone();
            self.reset("reset-placement", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("reset:{key}"), cx, |item| Item { transform: None, ..item.clone() });
            })
        };
        let number = |id: &'static str, prefix, value: f64, limit: f64, scale: f64, shown: String, set: Set, cx: &mut Context<Self>| {
            let key = key.clone();
            let target = SliderTarget {
                key: format!("slider:{id}"),
                min: -limit,
                max: limit,
                step: 1.,
                apply: Rc::new(move |this, value, cx| this.edit_transform(&key, id, cx, |next| set(next, value / scale))),
            };

            self.number(target, value, Number { prefix, shown, factor: 1. }, p, cx)
        };
        let (x, y) = (transform.x * width, transform.y * height);
        let position = Self::pair(
            number("text-x", Some("X"), x, width / 2., width, format!("{}", x.round() as i64), |next, value| next.x = value, cx),
            number("text-y", Some("Y"), y, height / 2., height, format!("{}", y.round() as i64), |next, value| next.y = value, cx),
        );
        let angle = transform.rotation;
        let rotation = number("text-rotation", None, angle, 180., 1., degrees(angle), |next, value| next.rotation = value, cx);
        let scale = (transform.scale * 100.0).round();
        let scale_key = key.clone();
        let rows = vec![
            self.slide("text-scale", t("agent.editing.scale"), scale, (20., 400., 1.), percent(scale), p, cx, move |this, value, cx| {
                this.edit_transform(&scale_key, "text-scale", cx, |next| next.scale = value / 100.0);
            }),
            field(t("desktop.cut.position"), None, position, p).into_any_element(),
            field(t("agent.editing.rotation"), None, rotation, p).into_any_element(),
        ];

        self.group("text-place", t("desktop.cut.place"), vec![reset], rows, p, cx).into_any_element()
    }

    fn text_motion_groups(&self, item: &Item, at: At, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let animation = item.animation.clone().unwrap_or(TextAnimation { enter: "none".into(), out: "none".into(), duration: 0.4 });
        let key = item.key.clone();
        let reset = {
            let key = key.clone();
            self.reset("reset-animation", p, cx, move |this, cx| {
                this.edit_item(&key, &format!("animationReset:{key}"), cx, |item| Item { animation: None, ..item.clone() });
            })
        };
        let options = |list: &[&str]| -> Vec<(String, String)> {
            list.iter().map(|value| (t(&format!("agent.editing.motion.{value}")), (*value).to_owned())).collect()
        };
        let write = |tag: &'static str, change: fn(&mut TextAnimation, &str)| {
            let (key, animation) = (key.clone(), animation.clone());

            move |this: &mut Self, value: &str, cx: &mut Context<Self>| {
                let mut next = animation.clone();

                change(&mut next, value);
                this.edit_item(&key, &format!("{tag}:{key}"), cx, move |item| Item { animation: Some(next.clone()), ..item.clone() });
            }
        };
        let enter = self.select_field(
            "motion-in",
            options(&TEXT_MOTIONS),
            animation.enter.clone(),
            p,
            write("in", |next, value| next.enter = value.to_owned()),
            cx,
        );
        let out = self.select_field(
            "motion-out",
            options(&TEXT_OUT_MOTIONS),
            animation.out.clone(),
            p,
            write("out", |next, value| next.out = value.to_owned()),
            cx,
        );
        let current = animation.clone();
        let duration = self.slide(
            "animation-duration",
            t("agent.editing.animationDuration"),
            animation.duration,
            (0.1, 2., 0.1),
            seconds(animation.duration),
            p,
            cx,
            move |this, value, cx| {
                let next = TextAnimation { duration: value, ..current.clone() };
                this.edit_item(&key, &format!("animationDuration:{key}"), cx, move |item| Item {
                    animation: Some(next.clone()),
                    ..item.clone()
                });
            },
        );
        let rows = vec![
            field(t("agent.editing.animationIn"), None, enter, p).into_any_element(),
            field(t("agent.editing.animationOut"), None, out, p).into_any_element(),
            duration,
        ];

        vec![
            self.group("text-motion", t("agent.editing.animation"), vec![reset], rows, p, cx).into_any_element(),
            self.length_group(item, at, p, cx),
        ]
    }

    /// 色板：七个预设色，`none` 时多一个「无」
    pub(super) fn swatches(
        &self,
        id: &str,
        value: Option<String>,
        none: bool,
        p: Palette,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut EditingStage, Option<String>, &mut Context<EditingStage>) + 'static,
    ) -> AnyElement {
        let on_pick: ColorCallback = std::rc::Rc::new(on_pick);
        let mut row = div().h_flex().flex_wrap().gap(px(6.)).items_center();

        if none {
            let pick = on_pick.clone();
            let active = value.is_none();

            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-none")))
                    .relative()
                    .size(px(24.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.surface)
                    .shadow(vec![inset_ring(if active { p.accent } else { p.border })])
                    .cursor_pointer()
                    .child(div().absolute().left(px(2.)).top(px(11.)).w(px(20.)).h(px(1.5)).bg(p.warning))
                    .tip(t("agent.editing.noColor"))
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, None, cx))),
            );
        }

        for color in TEXT_COLORS {
            let pick = on_pick.clone();
            let active = value.as_deref() == Some(color);

            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-{color}")))
                    .size(px(24.))
                    .rounded(px(8.))
                    .bg(parse_color(color))
                    .shadow(vec![inset_ring(if active { p.accent } else { p.border })])
                    .when(active, |swatch| swatch.border_2().border_color(p.accent))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, Some(color.to_owned()), cx))),
            );
        }

        // 色板之外的颜色
        let anchor = format!("{id}-custom");
        let custom = value.as_deref().is_some_and(|value| !TEXT_COLORS.contains(&value));
        let current = value.unwrap_or_else(|| "#ffffff".to_owned());

        row.child(
            div()
                .id(SharedString::from(anchor.clone()))
                .relative()
                .size(px(24.))
                .rounded(px(8.))
                .cursor_pointer()
                .child(color_wheel())
                .when(custom, |swatch| {
                    swatch.child(div().absolute().top_0().left_0().size_full().rounded_full().border_2().border_color(p.accent))
                })
                .child(self.measure(&anchor))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = Some(Menu::Color(ColorPick::new(anchor.clone(), &current, on_pick.clone())));
                    cx.notify();
                })),
        )
        .into_any_element()
    }
}

#[derive(Clone)]
enum TransitionSlot {
    Join,
    Enter,
    Exit,
}

#[derive(Clone)]
enum TransitionTarget {
    /// 主轨的片头（真）或片尾（假）
    Track(String, bool),
    Item(String, TransitionSlot),
}

fn color_value(color: &shotpoet_editor::ColorAdjust, field: ColorField) -> f64 {
    match field {
        ColorField::Brightness => color.brightness,
        ColorField::Contrast => color.contrast,
        ColorField::Saturation => color.saturation,
        ColorField::Temperature => color.temperature,
        ColorField::Tint => color.tint,
        ColorField::Highlights => color.highlights,
        ColorField::Shadows => color.shadows,
    }
    .unwrap_or(0.0)
}
