//! 属性面板：按选中片段的类型分组列出可调的参数（画面、裁剪、转场、调色、速度、声音、时长）与文字片段的属性

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{
    ColorField, CropSide, Effect, FILTER_PRESETS, Item, KeyframeProp, Layout, PACK_BASE, SourceKind, TEXT_COLORS, TEXT_MOTIONS,
    TEXT_OUT_MOTIONS, TRANSITION_KINDS, TextAnimation, TextStyle, Timeline, TrackKind, Transform, Transition, TransitionKind,
    edge_transition_kinds, find_item, has_keyframes, keyframe_at, overlay_transition_kinds, remove_keyframe, set_keyframe, set_value,
    value_at,
};

use super::color::{ColorCallback, ColorPick, color_wheel};
use super::panels::parse_color;
use shotpoet_engine::{PackKind, packs};

use super::timeline::{diamond, transition_label, transition_value};
use super::widgets::{Tip as _, chip, field, inset_ring, reset_button, section, segmented, switch};
use super::{EditingStage, Menu};
use crate::i18n::{t, t_with};
use crate::theme::{Palette, Typography};
use crate::ui::icon;

const MIN_LENGTH: f64 = 0.5;
const MAX_TRANSITION: f64 = 2.0;

fn percent(value: f64) -> String {
    format!("{}%", value.round() as i64)
}

fn seconds(value: f64) -> String {
    format!("{value:.1}s")
}

fn signed(value: f64) -> String {
    let rounded = value.round() as i64;

    if rounded > 0 { format!("+{rounded}") } else { rounded.to_string() }
}

fn transition_kind_of(value: &str) -> Option<TransitionKind> {
    TRANSITION_KINDS.into_iter().find(|kind| transition_value(*kind) == value)
}

impl EditingStage {
    /// 属性面板：宽 272、左侧一条竖分割线，栏内纵向滚动
    pub(super) fn render_inspector(
        &mut self,
        p: Palette,
        timeline: &Timeline,
        layout: &Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.store.read(cx).editing.selected.clone();
        let frame = div().id("inspector").flex_none().w(px(272.)).h_full().border_l_1().border_color(p.alpha2);
        let found = if selected.len() == 1 { find_item(timeline, &selected[0]) } else { None };

        let Some((track_index, item)) = found else {
            let text = if selected.len() > 1 {
                t_with("agent.editing.multiSelected", &[("count", selected.len().to_string())])
            } else {
                t("agent.editing.noSelection")
            };

            return frame
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_center()
                .t_body()
                .text_color(p.tertiary)
                .child(text)
                .into_any_element();
        };

        let track = timeline.tracks[track_index].clone();
        let item = item.clone();
        let store = self.store.read(cx);
        let source = store.sources.get(&item.key).cloned();
        let playhead = store.editing.playhead;
        let place = layout.placements.get(&item.key).copied();
        let length = place.map_or(0.0, |place| place.length);
        let start = place.map_or(0.0, |place| place.start);
        let local = (playhead - start).clamp(0.0, length);
        let inside = place.is_some_and(|place| playhead >= place.start && playhead <= place.start + place.length);
        let visual = track.kind == TrackKind::Video;
        let image = source.as_ref().is_some_and(|source| source.kind == SourceKind::Image);
        let timed = source.as_ref().is_some_and(|source| source.kind != SourceKind::Image);
        let sound = timed && track.kind != TrackKind::Text;
        let key = item.key.clone();

        if track.kind == TrackKind::Text {
            return self.render_text_inspector(frame, p, &item, length, window, cx);
        }

        let transform = item.transform.unwrap_or(Transform::IDENTITY);
        let crop = item.crop.unwrap_or(shotpoet_editor::Crop { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 });
        let color = item.color.clone().unwrap_or_default();
        let next = if track.is_main() {
            track.items.iter().position(|entry| entry.key == key).and_then(|index| track.items.get(index + 1))
        } else {
            None
        };
        let first = track.is_main() && track.items.first().is_some_and(|entry| entry.key == key);
        let last = track.is_main() && track.items.last().is_some_and(|entry| entry.key == key);

        // 已添加的效果排在最前
        let mut sections: Vec<AnyElement> = Vec::from_iter(self.pack_section(&item, track.kind == TrackKind::Audio, p, cx));

        // 画面
        if visual {
            let reset = {
                let key = key.clone();
                reset_button("reset-picture", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_item(&key, &format!("reset:{key}"), cx, |item| Item {
                        fx: shotpoet_editor::edit_fx(item, |fx| fx.blend = None).fx,
                        transform: None,
                        fit: None,
                        opacity: None,
                        keyframes: item.keyframes.as_ref().and_then(|frames| {
                            frames.get("volume").map(|volume| [("volume".to_owned(), volume.clone())].into_iter().collect())
                        }),
                        ..item.clone()
                    });
                }))
            };

            let fit = {
                let key = key.clone();
                let current = item.fit.clone().unwrap_or_else(|| "contain".to_owned());

                segmented(
                    "fit",
                    vec![(t("agent.editing.fitContain"), current == "contain"), (t("agent.editing.fitCover"), current == "cover")],
                    p,
                    move |index, this, _, cx| {
                        let fit = if index == 0 { "contain" } else { "cover" };
                        this.edit_item(&key, &format!("fit:{key}"), cx, |item| Item { fit: Some(fit.to_owned()), ..item.clone() });
                    },
                    cx,
                )
            };

            let mut children: Vec<AnyElement> = vec![fit.into_any_element()];

            children.push(self.animated(
                &item,
                KeyframeProp::Scale,
                "scale",
                t("agent.editing.scale"),
                100.0,
                10.0,
                400.0,
                1.0,
                percent,
                local,
                inside,
                p,
                cx,
            ));
            children.push(self.animated(
                &item,
                KeyframeProp::X,
                "x",
                t("agent.editing.positionX"),
                100.0,
                -100.0,
                100.0,
                1.0,
                percent,
                local,
                inside,
                p,
                cx,
            ));
            children.push(self.animated(
                &item,
                KeyframeProp::Y,
                "y",
                t("agent.editing.positionY"),
                100.0,
                -100.0,
                100.0,
                1.0,
                percent,
                local,
                inside,
                p,
                cx,
            ));
            children.push(self.animated(
                &item,
                KeyframeProp::Rotation,
                "rotation",
                t("agent.editing.rotation"),
                1.0,
                -180.0,
                180.0,
                1.0,
                |value| format!("{}°", value.round() as i64),
                local,
                inside,
                p,
                cx,
            ));
            children.push(self.animated(
                &item,
                KeyframeProp::Opacity,
                "opacity",
                t("agent.editing.opacity"),
                100.0,
                0.0,
                100.0,
                1.0,
                percent,
                local,
                inside,
                p,
                cx,
            ));

            children.push(
                div()
                    .h_flex()
                    .gap_2()
                    .child(self.flip_chip(
                        "flip-h",
                        "dock-left",
                        t("agent.editing.flipH"),
                        transform.flip_x.unwrap_or(false),
                        true,
                        &key,
                        p,
                        cx,
                    ))
                    .child(self.flip_chip(
                        "flip-v",
                        "dock-top",
                        t("agent.editing.flipV"),
                        transform.flip_y.unwrap_or(false),
                        false,
                        &key,
                        p,
                        cx,
                    ))
                    .into_any_element(),
            );

            if !track.is_main() {
                children.push(self.blend_field(&item, p, cx));
            }

            if image {
                let zoom = ((item.zoom.unwrap_or(1.0) - 1.0) * 100.0).round();
                let slider_key = key.clone();

                children.push(
                    field(
                        t("agent.editing.kenBurns"),
                        None,
                        self.slider(
                            "zoom-effect",
                            zoom,
                            -30.0,
                            50.0,
                            1.0,
                            signed_percent(zoom),
                            p,
                            move |this, value, cx| {
                                this.edit_item(&slider_key, &format!("zoom:{slider_key}"), cx, |item| {
                                    shotpoet_editor::set_zoom(item, value)
                                });
                            },
                            cx,
                        ),
                        p,
                    )
                    .into_any_element(),
                );
            }

            sections.push(section(t("agent.editing.picture"), Some(reset.into_any_element()), children, p).into_any_element());

            // 裁剪
            let reset = {
                let key = key.clone();
                reset_button("reset-crop", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_item(&key, &format!("cropReset:{key}"), cx, |item| Item { crop: None, ..item.clone() })
                }))
            };
            let sides = [
                ("left", CropSide::Left, crop.left),
                ("right", CropSide::Right, crop.right),
                ("top", CropSide::Top, crop.top),
                ("bottom", CropSide::Bottom, crop.bottom),
            ];
            let children: Vec<AnyElement> = sides
                .into_iter()
                .map(|(name, side, current)| {
                    let slider_key = key.clone();
                    let label = t(&format!("agent.editing.cropSides.{name}"));
                    let value = (current * 100.0).round();

                    field(
                        label,
                        None,
                        self.slider(
                            &format!("crop-{name}"),
                            value,
                            0.0,
                            45.0,
                            1.0,
                            percent(value),
                            p,
                            move |this, value, cx| {
                                this.edit_item(&slider_key, &format!("crop-{name}:{slider_key}"), cx, |item| {
                                    shotpoet_editor::set_crop(item, side, value)
                                });
                            },
                            cx,
                        ),
                        p,
                    )
                    .into_any_element()
                })
                .collect();

            sections.push(section(t("agent.editing.crop"), Some(reset.into_any_element()), children, p).into_any_element());
        }

        // 转场
        if visual && (if track.is_main() { first || last || next.is_some() } else { true }) {
            let main_key = track.key.clone();
            let reset = {
                let key = key.clone();
                let main_key = main_key.clone();
                let main = track.is_main();

                reset_button("reset-transition", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
                    let key = key.clone();
                    let main_key = main_key.clone();

                    this.store.update(cx, |store, cx| {
                        let mut timeline = store.current_timeline();

                        for track in &mut timeline.tracks {
                            if main && track.key == main_key {
                                let (first, last) = (
                                    track.items.first().is_some_and(|item| item.key == key),
                                    track.items.last().is_some_and(|item| item.key == key),
                                );

                                if first {
                                    track.intro = None;
                                }

                                if last {
                                    track.outro = None;
                                }
                            }

                            for item in &mut track.items {
                                if item.key == key {
                                    if main {
                                        item.transition = None;
                                        *item = shotpoet_editor::set_transition_pack(item, None);
                                    } else {
                                        item.enter = None;
                                        item.exit = None;
                                    }
                                }
                            }
                        }

                        store.change(timeline, Some(format!("transitionReset:{key}")), cx);
                    });
                }))
            };

            let mut children: Vec<AnyElement> = Vec::new();

            if track.is_main() {
                if first {
                    children.push(self.transition_field(
                        "intro",
                        t("agent.editing.places.intro"),
                        edge_transition_kinds(),
                        track.intro,
                        None,
                        TransitionTarget::Track(main_key.clone(), true),
                        p,
                        cx,
                    ));
                }

                if next.is_some() {
                    children.push(self.transition_field(
                        "join",
                        t("agent.editing.toNext"),
                        TRANSITION_KINDS.to_vec(),
                        item.transition,
                        shotpoet_editor::transition_pack(&item),
                        TransitionTarget::Item(key.clone(), TransitionSlot::Join),
                        p,
                        cx,
                    ));
                    children.extend(self.join_fields(&item, p, cx));
                }

                if last {
                    children.push(self.transition_field(
                        "outro",
                        t("agent.editing.places.outro"),
                        edge_transition_kinds(),
                        track.outro,
                        None,
                        TransitionTarget::Track(main_key.clone(), false),
                        p,
                        cx,
                    ));
                }
            } else {
                children.push(self.transition_field(
                    "enter",
                    t("agent.editing.animationIn"),
                    overlay_transition_kinds(),
                    item.enter,
                    None,
                    TransitionTarget::Item(key.clone(), TransitionSlot::Enter),
                    p,
                    cx,
                ));
                children.push(self.transition_field(
                    "exit",
                    t("agent.editing.animationOut"),
                    overlay_transition_kinds(),
                    item.exit,
                    None,
                    TransitionTarget::Item(key.clone(), TransitionSlot::Exit),
                    p,
                    cx,
                ));
            }

            sections.push(section(t("agent.editing.transition"), Some(reset.into_any_element()), children, p).into_any_element());
        }

        // 调色
        if visual {
            let reset = {
                let key = key.clone();
                reset_button("reset-color", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_item(&key, &format!("colorReset:{key}"), cx, |item| Item { color: None, ..item.clone() })
                }))
            };

            let mut options = vec![(t("agent.editing.filters.none"), String::new())];
            options.extend(FILTER_PRESETS.iter().map(|preset| (t(&format!("agent.editing.filters.{preset}")), (*preset).to_owned())));

            let select_key = key.clone();
            let filter = self.select_field(
                "filter",
                options,
                color.filter.clone().unwrap_or_default(),
                p,
                move |this, value, cx| {
                    this.edit_item(&select_key, &format!("filter:{select_key}"), cx, |item| {
                        shotpoet_editor::set_filter(item, (!value.is_empty()).then_some(value))
                    });
                },
                cx,
            );

            let mut children: Vec<AnyElement> = vec![filter];

            if color.filter.is_some() {
                let slider_key = key.clone();
                let value = (color.strength.unwrap_or(1.0) * 100.0).round();

                children.push(
                    field(
                        t("agent.editing.filterStrength"),
                        None,
                        self.slider(
                            "filter-strength",
                            value,
                            0.0,
                            100.0,
                            1.0,
                            percent(value),
                            p,
                            move |this, value, cx| {
                                this.edit_item(&slider_key, &format!("strength:{slider_key}"), cx, |item| {
                                    shotpoet_editor::set_filter_strength(item, value)
                                });
                            },
                            cx,
                        ),
                        p,
                    )
                    .into_any_element(),
                );
            }

            for color_field in ColorField::ALL {
                let slider_key = key.clone();
                let name = color_field.name();
                let current = color_value(&color, color_field);
                let value = (current * 100.0).round();

                children.push(
                    field(
                        t(&format!("agent.editing.adjust.{name}")),
                        None,
                        self.slider(
                            &format!("adjust-{name}"),
                            value,
                            -100.0,
                            100.0,
                            1.0,
                            signed(value),
                            p,
                            move |this, value, cx| {
                                this.edit_item(&slider_key, &format!("{name}:{slider_key}"), cx, |item| {
                                    shotpoet_editor::set_color(item, color_field, value)
                                });
                            },
                            cx,
                        ),
                        p,
                    )
                    .into_any_element(),
                );
            }

            sections.push(section(t("agent.editing.color"), Some(reset.into_any_element()), children, p).into_any_element());
        }

        // 蒙版、抠像与防抖
        if visual {
            sections.push(self.mask_section(&item, p, cx));
            sections.push(self.cutout_section(&item, p, cx));

            if !image {
                sections.push(self.stabilize_section(&item, p, cx));
            }
        }

        // 速度
        if timed {
            let reset = {
                let key = key.clone();
                reset_button("reset-speed", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_item(&key, &format!("speed:{key}"), cx, |item| {
                        shotpoet_editor::edit_fx(&Item { speed: None, ..item.clone() }, |fx| fx.curve = None)
                    })
                }))
            };
            let current = item.speed.unwrap_or(1.0);
            let slider_key = key.clone();
            let mut children = vec![
                self.slider(
                    "speed",
                    current,
                    0.25,
                    4.0,
                    0.05,
                    format!("{}×", (current * 100.0).round() / 100.0),
                    p,
                    move |this, value, cx| {
                        this.edit_item(&slider_key, &format!("speed:{slider_key}"), cx, |item| shotpoet_editor::set_speed(item, value));
                    },
                    cx,
                )
                .into_any_element(),
            ];

            children.push(
                div()
                    .h_flex()
                    .gap_2()
                    .children([0.5, 1.0, 1.5, 2.0].into_iter().map(|value: f64| {
                        let key = key.clone();
                        let active = (current - value).abs() < 1e-9;

                        div()
                            .id(SharedString::from(format!("speed-{value}")))
                            .h(px(28.))
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.))
                            .t_caption()
                            .cursor_pointer()
                            .when(active, |chip| chip.bg(p.primary).text_color(p.inverse))
                            .when(!active, |chip| {
                                chip.bg(p.surface_hover).text_color(p.primary).hover(move |style| style.bg(p.surface_pressed))
                            })
                            .child(format!("{value}×"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_item(&key, &format!("speedPreset:{key}"), cx, |item| shotpoet_editor::set_speed(item, value))
                            }))
                    }))
                    .into_any_element(),
            );

            children.push(self.curve_field(&item, p, cx));

            sections.push(section(t("agent.editing.speed"), Some(reset.into_any_element()), children, p).into_any_element());
        }

        // 声音
        if sound {
            let reset = {
                let key = key.clone();
                reset_button("reset-audio", t("agent.editing.reset"), p).on_click(
                    cx.listener(move |this, _, _, cx| this.edit_item(&key, &format!("audioReset:{key}"), cx, shotpoet_editor::reset_audio)),
                )
            };
            let muted = item.muted.unwrap_or(false);
            let mute_key = key.clone();
            let mut children: Vec<AnyElement> = vec![
                div()
                    .id("mute-row")
                    .h_flex()
                    .h(px(32.))
                    .items_center()
                    .justify_between()
                    .t_body()
                    .text_color(p.primary)
                    .cursor_pointer()
                    .child(t("agent.editing.mute"))
                    .child(switch("mute-switch", muted, p))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_item(&mute_key, &format!("muted:{mute_key}"), cx, move |item| shotpoet_editor::set_muted(item, !muted))
                    }))
                    .into_any_element(),
            ];

            children.push(self.animated(
                &item,
                KeyframeProp::Volume,
                "volume",
                t("agent.editing.volume"),
                100.0,
                0.0,
                200.0,
                1.0,
                percent,
                local,
                inside,
                p,
                cx,
            ));

            if visual && !muted {
                let detach_key = key.clone();

                children.push(
                    div()
                        .id("detach")
                        .h_flex()
                        .h(px(32.))
                        .gap_2()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(p.surface_hover)
                        .t_caption()
                        .text_color(p.primary)
                        .cursor_pointer()
                        .hover(move |style| style.bg(p.surface_pressed))
                        .child(icon("music", 16, p.primary))
                        .child(t("agent.editing.detachAudio"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = detach_key.clone();
                            this.store.update(cx, |store, cx| store.detach_audio(&key, cx));
                        }))
                        .into_any_element(),
                );
            }

            let limit = (length / 2.0).clamp(0.0, 5.0);

            if limit >= 0.1 {
                for (id, label, current, fade_in) in [
                    ("fade-in", t("agent.editing.fadeIn"), item.fade_in.unwrap_or(0.0), true),
                    ("fade-out", t("agent.editing.fadeOut"), item.fade_out.unwrap_or(0.0), false),
                ] {
                    let slider_key = key.clone();
                    let value = current.min(limit);

                    children.push(
                        field(
                            label,
                            None,
                            self.slider(
                                id,
                                value,
                                0.0,
                                limit,
                                0.1,
                                seconds(value),
                                p,
                                move |this, value, cx| {
                                    this.edit_item(&slider_key, &format!("{id}:{slider_key}"), cx, |item| {
                                        if fade_in {
                                            shotpoet_editor::set_fade_in(item, value)
                                        } else {
                                            shotpoet_editor::set_fade_out(item, value)
                                        }
                                    });
                                },
                                cx,
                            ),
                            p,
                        )
                        .into_any_element(),
                    );
                }
            }

            sections.push(section(t("agent.editing.audio"), Some(reset.into_any_element()), children, p).into_any_element());
        }

        // 时长（图片）
        if image {
            let slider_key = key.clone();
            let value = (length * 10.0).round() / 10.0;

            sections.push(
                section(
                    t("agent.editing.durationTitle"),
                    None,
                    vec![
                        self.slider(
                            "duration",
                            value,
                            MIN_LENGTH,
                            30f64.max(length.ceil()),
                            0.1,
                            seconds(value),
                            p,
                            move |this, value, cx| {
                                this.edit_item(&slider_key, &format!("duration:{slider_key}"), cx, |item| Item {
                                    duration: Some(value),
                                    ..item.clone()
                                });
                            },
                            cx,
                        )
                        .into_any_element(),
                    ],
                    p,
                )
                .into_any_element(),
            );
        }

        sections.push(
            div()
                .pb_4()
                .t_caption()
                .text_color(p.tertiary)
                .child(t_with("agent.editing.clipLength", &[("seconds", format!("{length:.2}"))]))
                .into_any_element(),
        );

        frame
            .child(
                div()
                    .id("inspector-scroll")
                    .track_scroll(&self.inspector_scroll)
                    .v_flex()
                    .gap_6()
                    .size_full()
                    .overflow_y_scroll()
                    .px_4()
                    .py(px(1.))
                    .children(sections),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn flip_chip(
        &self,
        id: &'static str,
        name: &'static str,
        label: String,
        active: bool,
        horizontal: bool,
        key: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = key.to_owned();

        chip(id, active, p)
            .child(icon(name, 16, if active { p.inverse } else { p.primary }))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit_item(&key, &format!("{id}:{key}"), cx, move |item| shotpoet_editor::toggle_flip(item, horizontal))
            }))
            .into_any_element()
    }

    /// 可设关键帧的滑块：标签右侧的菱形在播放头处加上或删掉关键帧，有关键帧时调整这一项改的是播放头处的关键帧
    #[allow(clippy::too_many_arguments)]
    fn animated(
        &self,
        item: &Item,
        prop: KeyframeProp,
        id: &'static str,
        label: String,
        scale: f64,
        min: f64,
        max: f64,
        step: f64,
        format: fn(f64) -> String,
        local: f64,
        inside: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = item.key.clone();
        let existing = keyframe_at(item, prop, local).is_some();
        let any = has_keyframes(item, prop);
        let value = (value_at(item, prop, local) * scale).round();
        let tip = t(if existing { "agent.editing.removeKeyframe" } else { "agent.editing.addKeyframe" });
        let color = if any { p.accent } else { p.tertiary };
        let diamond_key = key.clone();

        let trail = div()
            .id(SharedString::from(format!("keyframe-{id}")))
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .when(inside, |button| button.cursor_pointer().hover(move |style| style.bg(p.surface_hover)))
            .when(!inside, |button| button.opacity(0.4))
            .child(diamond_outline(color, p.surface_hover, existing))
            .tip(tip)
            .when(inside, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    let key = diamond_key.clone();
                    this.keyframe_toggle(&key, prop, cx);
                }))
            })
            .into_any_element();

        let slider_key = key.clone();

        field(
            label,
            Some(trail),
            self.slider(
                id,
                value,
                min,
                max,
                step,
                format(value),
                p,
                move |this, value, cx| this.animate(&slider_key, prop, value / scale, cx),
                cx,
            ),
            p,
        )
        .into_any_element()
    }

    /// 播放头在片段里的时间
    fn local_time(&self, key: &str, cx: &App) -> f64 {
        let (_, layout) = self.snapshot(cx);
        let playhead = self.store.read(cx).editing.playhead;

        layout.placements.get(key).map_or(0.0, |place| (playhead - place.start).clamp(0.0, place.length))
    }

    fn animate(&mut self, key: &str, prop: KeyframeProp, value: f64, cx: &mut Context<Self>) {
        let local = self.local_time(key, cx);

        self.edit_item(key, &format!("{}:{key}", prop.as_str()), cx, move |item| set_value(item, prop, local, value));
    }

    fn keyframe_toggle(&mut self, key: &str, prop: KeyframeProp, cx: &mut Context<Self>) {
        let local = self.local_time(key, cx);

        self.edit_item(key, &format!("keyframe:{key}"), cx, move |item| {
            if keyframe_at(item, prop, local).is_some() {
                remove_keyframe(item, prop, local)
            } else {
                set_keyframe(item, prop, local, value_at(item, prop, local))
            }
        });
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

    fn render_text_inspector(
        &mut self,
        frame: Stateful<Div>,
        p: Palette,
        item: &Item,
        length: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let style: TextStyle = shotpoet_editor::style_of(item);
        let transform = item.transform.unwrap_or(Transform::IDENTITY);
        let animation = item.animation.clone().unwrap_or(TextAnimation { enter: "none".into(), out: "none".into(), duration: 0.4 });
        let key = item.key.clone();

        // 文字输入框显示选中的文字片段的内容
        if self.text_for.as_deref() != Some(key.as_str()) {
            self.text_for = Some(key.clone());

            let text = item.text.clone().unwrap_or_default();

            self.text_input.update(cx, |input, cx| input.set_value(text, window, cx));

            if self.focus_text {
                self.focus_text = false;
                self.text_input.update(cx, |input, cx| input.focus(window, cx));
            }
        }

        let set_style = |key: &str, id: &'static str, change: Box<dyn Fn(&mut TextStyle)>, this: &mut Self, cx: &mut Context<Self>| {
            this.edit_item(key, &format!("{id}:{key}"), cx, move |item| {
                let mut next = shotpoet_editor::style_of(item);
                change(&mut next);
                Item { style: Some(next), ..item.clone() }
            });
        };
        let _ = set_style;

        macro_rules! style_setter {
            ($id:literal, $change:expr) => {{
                let key = key.clone();
                move |this: &mut EditingStage, cx: &mut Context<EditingStage>| {
                    let change = $change;
                    this.edit_item(&key, &format!("{}:{}", $id, key), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        change(&mut next);
                        Item { style: Some(next), ..item.clone() }
                    });
                }
            }};
        }

        let _ = style_setter!("noop", |_: &mut TextStyle| {});

        let mut text_children: Vec<AnyElement> = Vec::new();

        text_children.push(Textarea::new(&self.text_input).h(px(80.)).into_any_element());

        // 字体
        let fonts = ["sans", "serif", "rounded", "mono"];
        let font_key = key.clone();
        text_children.push(
            segmented(
                "font",
                fonts.iter().map(|font| (t(&format!("agent.editing.fonts.{font}")), style.font == *font)).collect(),
                p,
                move |index, this, _, cx| {
                    let font = fonts[index].to_owned();
                    this.edit_item(&font_key, &format!("font:{font_key}"), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.font = font.clone();
                        Item { style: Some(next), ..item.clone() }
                    });
                },
                cx,
            )
            .into_any_element(),
        );

        // 字号
        let size_key = key.clone();
        let size_value = (style.size * 1000.0).round() / 10.0;
        text_children.push(
            field(
                t("agent.editing.fontSize"),
                None,
                self.slider(
                    "font-size",
                    size_value,
                    1.5,
                    15.0,
                    0.1,
                    format!("{size_value:.1}%"),
                    p,
                    move |this, value, cx| {
                        this.edit_item(&size_key, &format!("size:{size_key}"), cx, move |item| {
                            let mut next = shotpoet_editor::style_of(item);
                            next.size = value / 100.0;
                            Item { style: Some(next), ..item.clone() }
                        });
                    },
                    cx,
                ),
                p,
            )
            .into_any_element(),
        );

        // 粗体与斜体
        let bold_key = key.clone();
        let italic_key = key.clone();
        text_children.push(
            div()
                .h_flex()
                .gap_2()
                .child(self.toggle("bold", t("agent.editing.bold"), style.weight == 700, p, cx, move |this, cx| {
                    this.edit_item(&bold_key, &format!("weight:{bold_key}"), cx, |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.weight = if next.weight == 700 { 400 } else { 700 };
                        Item { style: Some(next), ..item.clone() }
                    });
                }))
                .child(self.toggle("italic", t("agent.editing.italic"), style.italic.unwrap_or(false), p, cx, move |this, cx| {
                    this.edit_item(&italic_key, &format!("italic:{italic_key}"), cx, |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.italic = (!next.italic.unwrap_or(false)).then_some(true);
                        Item { style: Some(next), ..item.clone() }
                    });
                }))
                .into_any_element(),
        );

        // 对齐
        let aligns = ["left", "center", "right"];
        let align_key = key.clone();
        text_children.push(
            segmented(
                "align",
                aligns.iter().map(|align| (t(&format!("agent.editing.aligns.{align}")), style.align == *align)).collect(),
                p,
                move |index, this, _, cx| {
                    let align = aligns[index].to_owned();
                    this.edit_item(&align_key, &format!("align:{align_key}"), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.align = align.clone();
                        Item { style: Some(next), ..item.clone() }
                    });
                },
                cx,
            )
            .into_any_element(),
        );

        // 颜色、描边、背景
        let color_key = key.clone();
        text_children.push(
            field(
                t("agent.editing.textColor"),
                None,
                self.swatches("text-color", Some(style.color.clone()), false, p, cx, move |this, color, cx| {
                    this.edit_item(&color_key, &format!("color:{color_key}"), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.color = color.clone().unwrap_or_else(|| "#ffffff".to_owned());
                        Item { style: Some(next), ..item.clone() }
                    });
                }),
                p,
            )
            .into_any_element(),
        );

        let stroke_key = key.clone();
        let stroke_color_key = key.clone();
        let stroke_value = ((style.stroke.unwrap_or(0.0)) * 100.0).round();
        let mut stroke_content = div().v_flex().gap(px(8.)).child(self.slider(
            "stroke",
            stroke_value,
            0.0,
            30.0,
            1.0,
            percent(stroke_value),
            p,
            move |this, value, cx| {
                this.edit_item(&stroke_key, &format!("stroke:{stroke_key}"), cx, move |item| {
                    let mut next = shotpoet_editor::style_of(item);
                    next.stroke = Some(value / 100.0);
                    Item { style: Some(next), ..item.clone() }
                });
            },
            cx,
        ));

        if style.stroke.unwrap_or(0.0) > 0.0 {
            stroke_content =
                stroke_content.child(self.swatches("stroke-color", style.stroke_color.clone(), false, p, cx, move |this, color, cx| {
                    this.edit_item(&stroke_color_key, &format!("strokeColor:{stroke_color_key}"), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.stroke_color = Some(color.clone().unwrap_or_else(|| "#000000".to_owned()));
                        Item { style: Some(next), ..item.clone() }
                    });
                }));
        }

        text_children.push(field(t("agent.editing.stroke"), None, stroke_content, p).into_any_element());

        let background_key = key.clone();
        text_children.push(
            field(
                t("agent.editing.background"),
                None,
                self.swatches("background", style.background.clone(), true, p, cx, move |this, color, cx| {
                    this.edit_item(&background_key, &format!("background:{background_key}"), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.background = color.clone();
                        Item { style: Some(next), ..item.clone() }
                    });
                }),
                p,
            )
            .into_any_element(),
        );

        // 阴影
        let shadow_key = key.clone();
        let shadow = style.shadow.unwrap_or(false);
        text_children.push(
            div()
                .id("shadow-row")
                .h_flex()
                .h(px(32.))
                .items_center()
                .justify_between()
                .t_body()
                .text_color(p.primary)
                .cursor_pointer()
                .child(t("agent.editing.shadow"))
                .child(switch("shadow-switch", shadow, p))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_item(&shadow_key, &format!("shadow:{shadow_key}"), cx, move |item| {
                        let mut next = shotpoet_editor::style_of(item);
                        next.shadow = Some(!shadow);
                        Item { style: Some(next), ..item.clone() }
                    });
                }))
                .into_any_element(),
        );

        // 行距与文字框宽度
        let line_key = key.clone();
        text_children.push(
            field(
                t("agent.editing.lineHeight"),
                None,
                self.slider(
                    "line-height",
                    style.line_height,
                    0.8,
                    2.4,
                    0.05,
                    format!("{:.2}", style.line_height),
                    p,
                    move |this, value, cx| {
                        this.edit_item(&line_key, &format!("lineHeight:{line_key}"), cx, move |item| {
                            let mut next = shotpoet_editor::style_of(item);
                            next.line_height = value;
                            Item { style: Some(next), ..item.clone() }
                        });
                    },
                    cx,
                ),
                p,
            )
            .into_any_element(),
        );

        let width_key = key.clone();
        let width_value = (style.width * 100.0).round();
        text_children.push(
            field(
                t("agent.editing.boxWidth"),
                None,
                self.slider(
                    "box-width",
                    width_value,
                    10.0,
                    100.0,
                    1.0,
                    percent(width_value),
                    p,
                    move |this, value, cx| {
                        this.edit_item(&width_key, &format!("width:{width_key}"), cx, move |item| {
                            let mut next = shotpoet_editor::style_of(item);
                            next.width = value / 100.0;
                            Item { style: Some(next), ..item.clone() }
                        });
                    },
                    cx,
                ),
                p,
            )
            .into_any_element(),
        );

        if item.subtitle.unwrap_or(false) {
            let source = item.clone();

            text_children.push(
                div()
                    .id("apply-all-subtitles")
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(p.surface_hover)
                    .t_caption()
                    .text_color(p.primary)
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_pressed))
                    .child(t("agent.editing.applyAllSubtitles"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let source = source.clone();

                        this.store.update(cx, |store, cx| {
                            let next = shotpoet_editor::apply_to_all_subtitles(&store.current_timeline(), &source);
                            store.change(next, None, cx);
                        });
                    }))
                    .into_any_element(),
            );
        }

        let mut sections: Vec<AnyElement> = vec![section(t("agent.editing.textTitle"), None, text_children, p).into_any_element()];

        // 位置
        let reset_key = key.clone();
        let reset = reset_button("reset-placement", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
            this.edit_item(&reset_key, &format!("reset:{reset_key}"), cx, |item| Item { transform: None, ..item.clone() })
        }));
        let mut placement: Vec<AnyElement> = Vec::new();

        for (id, label, value, min, max, format, apply) in [
            ("text-x", t("agent.editing.positionX"), (transform.x * 100.0).round(), -50.0, 50.0, percent as fn(f64) -> String, 0usize),
            ("text-y", t("agent.editing.positionY"), (transform.y * 100.0).round(), -50.0, 50.0, percent, 1),
            ("text-scale", t("agent.editing.scale"), (transform.scale * 100.0).round(), 20.0, 400.0, percent, 2),
            (
                "text-rotation",
                t("agent.editing.rotation"),
                transform.rotation.round(),
                -180.0,
                180.0,
                |value| format!("{}°", value.round() as i64),
                3,
            ),
        ] {
            let slider_key = key.clone();

            placement.push(
                field(
                    label,
                    None,
                    self.slider(
                        id,
                        value,
                        min,
                        max,
                        1.0,
                        format(value),
                        p,
                        move |this, value, cx| {
                            this.edit_item(&slider_key, &format!("{id}:{slider_key}"), cx, move |item| {
                                let mut next = item.transform.unwrap_or(Transform::IDENTITY);

                                match apply {
                                    0 => next.x = value / 100.0,
                                    1 => next.y = value / 100.0,
                                    2 => next.scale = value / 100.0,
                                    _ => next.rotation = value,
                                }

                                Item { transform: Some(next), ..item.clone() }
                            });
                        },
                        cx,
                    ),
                    p,
                )
                .into_any_element(),
            );
        }

        sections.push(section(t("agent.editing.placement"), Some(reset.into_any_element()), placement, p).into_any_element());

        // 动画
        let reset_key = key.clone();
        let reset = reset_button("reset-animation", t("agent.editing.reset"), p).on_click(cx.listener(move |this, _, _, cx| {
            this.edit_item(&reset_key, &format!("animationReset:{reset_key}"), cx, |item| Item { animation: None, ..item.clone() })
        }));
        let motion_options = |list: &[&str]| -> Vec<(String, String)> {
            list.iter().map(|value| (t(&format!("agent.editing.motion.{value}")), (*value).to_owned())).collect()
        };
        let in_key = key.clone();
        let out_key = key.clone();
        let duration_key = key.clone();
        let animation_in = animation.clone();
        let animation_out = animation.clone();
        let duration_animation = animation.clone();

        let animation_children = vec![
            field(
                t("agent.editing.animationIn"),
                None,
                self.select_field(
                    "motion-in",
                    motion_options(&TEXT_MOTIONS),
                    animation.enter.clone(),
                    p,
                    move |this, value, cx| {
                        let animation = TextAnimation { enter: value.to_owned(), ..animation_in.clone() };
                        this.edit_item(&in_key, &format!("in:{in_key}"), cx, move |item| Item {
                            animation: Some(animation.clone()),
                            ..item.clone()
                        });
                    },
                    cx,
                ),
                p,
            )
            .into_any_element(),
            field(
                t("agent.editing.animationOut"),
                None,
                self.select_field(
                    "motion-out",
                    motion_options(&TEXT_OUT_MOTIONS),
                    animation.out.clone(),
                    p,
                    move |this, value, cx| {
                        let animation = TextAnimation { out: value.to_owned(), ..animation_out.clone() };
                        this.edit_item(&out_key, &format!("out:{out_key}"), cx, move |item| Item {
                            animation: Some(animation.clone()),
                            ..item.clone()
                        });
                    },
                    cx,
                ),
                p,
            )
            .into_any_element(),
            field(
                t("agent.editing.animationDuration"),
                None,
                self.slider(
                    "animation-duration",
                    animation.duration,
                    0.1,
                    2.0,
                    0.1,
                    seconds(animation.duration),
                    p,
                    move |this, value, cx| {
                        let animation = TextAnimation { duration: value, ..duration_animation.clone() };
                        this.edit_item(&duration_key, &format!("animationDuration:{duration_key}"), cx, move |item| Item {
                            animation: Some(animation.clone()),
                            ..item.clone()
                        });
                    },
                    cx,
                ),
                p,
            )
            .into_any_element(),
        ];

        sections.push(section(t("agent.editing.animation"), Some(reset.into_any_element()), animation_children, p).into_any_element());

        // 时长
        let slider_key = key.clone();
        let value = (length * 10.0).round() / 10.0;

        sections.push(
            section(
                t("agent.editing.durationTitle"),
                None,
                vec![
                    self.slider(
                        "text-duration",
                        value,
                        MIN_LENGTH,
                        30f64.max(length.ceil()),
                        0.1,
                        seconds(value),
                        p,
                        move |this, value, cx| {
                            this.edit_item(&slider_key, &format!("duration:{slider_key}"), cx, move |item| Item {
                                duration: Some(value),
                                ..item.clone()
                            });
                        },
                        cx,
                    )
                    .into_any_element(),
                ],
                p,
            )
            .into_any_element(),
        );

        sections.push(div().h(px(16.)).into_any_element());

        frame
            .child(
                div()
                    .id("inspector-scroll")
                    .track_scroll(&self.inspector_scroll)
                    .v_flex()
                    .gap_6()
                    .size_full()
                    .overflow_y_scroll()
                    .px_4()
                    .py(px(1.))
                    .children(sections),
            )
            .into_any_element()
    }

    fn toggle(
        &self,
        id: &'static str,
        label: String,
        active: bool,
        p: Palette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut EditingStage, &mut Context<EditingStage>) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(32.))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .t_caption()
            .cursor_pointer()
            .when(active, |chip| chip.bg(p.primary).text_color(p.inverse))
            .when(!active, |chip| chip.bg(p.surface_hover).text_color(p.primary).hover(move |style| style.bg(p.surface_pressed)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
            .into_any_element()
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

fn signed_percent(value: f64) -> String {
    format!("{}%", signed(value))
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

/// 关键帧按钮的菱形：有关键帧时实心，否则只有边
fn diamond_outline(color: Rgba, background: Rgba, filled: bool) -> impl IntoElement {
    let _ = background;

    if filled { diamond(color, color, 7.).into_any_element() } else { diamond(background, color, 6.).into_any_element() }
}
