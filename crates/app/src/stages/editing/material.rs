//! 素材栏：媒体（段落采用的视频）、音频、效果与文字页签，以及把素材拖进时间轴

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{Item, Material, MaterialKind, SourceKind};

use super::timeline::{duration_label, sound_icon};
use super::widgets::Tip as _;
use super::{Choice, EditingStage, Gesture, MaterialTab, Menu};
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 素材栏里的一项：`poster` 为预览图地址，`file` 为原文件地址，`item` 为加入时间线时的片段（不含标识）
#[derive(Clone)]
pub struct MaterialView {
    pub key: String,
    pub label: String,
    pub badge: Option<String>,
    pub version: Option<String>,
    pub kind: MaterialKind,
    pub poster: Option<String>,
    pub file: Option<String>,
    pub seconds: f64,
    pub item: Item,
}

impl MaterialView {
    fn material(&self) -> Material {
        Material { kind: self.kind, item: self.item.clone(), seconds: self.seconds }
    }
}

/// 拖动中的素材：浮层按卡片的大小跟随指针
#[derive(Clone)]
pub struct MaterialDrag {
    pub material: MaterialView,
    pub origin: Point<Pixels>,
    pub grab: Point<Pixels>,
    pub size: Size<Pixels>,
    pub pointer: Point<Pixels>,
    pub started: bool,
}

fn parse_ratio(label: &str) -> f32 {
    let mut parts = label.split(':');

    match (parts.next().and_then(|value| value.parse::<f32>().ok()), parts.next().and_then(|value| value.parse::<f32>().ok())) {
        (Some(width), Some(height)) if width > 0.0 && height > 0.0 => width / height,
        _ => 16.0 / 9.0,
    }
}

impl EditingStage {
    /// 当前范围的画幅比
    pub(super) fn scope_ratio(&self, cx: &App) -> f32 {
        let store = self.store.read(cx);
        let Some(board) = store.board.as_ref() else { return 16.0 / 9.0 };
        if store.canvas_board.is_some() {
            return store.cut_format(board, "", &store.current_timeline()).ratio as f32;
        }
        let scope = store.editing_scope();
        let label = board
            .episodes
            .iter()
            .find(|episode| episode.key == scope)
            .and_then(|episode| episode.ratio.clone())
            .filter(|ratio| !ratio.is_empty())
            .unwrap_or_else(|| board.project.ratio.clone());

        parse_ratio(&label)
    }

    /// 各段落采用的视频（按段落序号），合集时列出所有集
    fn video_materials(&self, cx: &App) -> Vec<MaterialView> {
        let store = self.store.read(cx);
        let Some(board) = store.board.as_ref() else { return Vec::new() };
        let scope = store.editing_scope();
        if store.canvas_board.is_some() {
            return self.canvas_materials(false, cx);
        }
        let mut episodes: Vec<_> = board.episodes.iter().filter(|episode| scope.is_empty() || episode.key == scope).collect();

        episodes.sort_by_key(|episode| episode.number);

        let mut out = Vec::new();

        for episode in episodes {
            let mut shots: Vec<_> = board.shots.iter().filter(|shot| shot.episode == episode.key).collect();

            shots.sort_by_key(|shot| shot.number);

            for shot in shots {
                let Some(media) = shot.media.iter().find(|media| media.kind == "video" && media.adopted && media.status == "ready") else {
                    continue;
                };
                let item = Item { media: Some(media.key.clone()), ..Item::default() };
                let Some(source) = board.source_of(&item).filter(|source| source.kind == SourceKind::Video) else { continue };
                let label = if shot.name.trim().is_empty() {
                    format!("{:02}", shot.number)
                } else {
                    format!("{:02} {}", shot.number, shot.name.trim())
                };

                out.push(MaterialView {
                    key: media.key.clone(),
                    label,
                    badge: scope.is_empty().then(|| format!("EP {:02}", episode.number)),
                    version: Some(t_with("agent.editing.version", &[("version", media.number.to_string())])),
                    kind: MaterialKind::Video,
                    poster: Some(source.src.clone()).filter(|src| !src.is_empty()),
                    file: board.source_file(&item),
                    seconds: source.duration,
                    item: Item { shot: Some(shot.key.clone()), media: Some(media.key.clone()), source_in: Some(0.0), ..Item::default() },
                });
            }
        }

        out
    }

    fn audio_materials(&self, cx: &App) -> Vec<MaterialView> {
        let mut clips = self.canvas_materials(true, cx);
        let ids: std::collections::HashSet<_> = clips.iter().filter_map(|m| m.item.upload.clone()).collect();
        clips.extend(self.store.read(cx).editing.audios.iter().filter(|u| !ids.contains(&u.output.id)).map(|upload| MaterialView {
            key: upload.output.id.clone(),
            label: if upload.title.is_empty() { upload.output.id.clone() } else { upload.title.clone() },
            badge: None,
            version: None,
            kind: MaterialKind::Audio,
            poster: None,
            file: upload.output.file.clone(),
            seconds: upload.output.duration as f64,
            item: Item { upload: Some(upload.output.id.clone()), source_in: Some(0.0), ..Item::default() },
        }));
        clips
    }

    // —— 拖动 ——

    fn material_down(&mut self, material: MaterialView, position: Point<Pixels>, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.gesture = Some(Gesture::Material(Box::new(MaterialDrag {
            material,
            origin: position,
            grab: point(position.x - bounds.origin.x, position.y - bounds.origin.y),
            size: bounds.size,
            pointer: position,
            started: false,
        })));
        cx.notify();
    }

    pub(super) fn material_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Gesture::Material(drag)) = self.gesture.as_ref() else { return };
        let mut drag = drag.clone();
        let moved = (f32::from(position.x - drag.origin.x).powi(2) + f32::from(position.y - drag.origin.y).powi(2)).sqrt();

        if !drag.started && moved <= 4.0 {
            return;
        }

        drag.started = true;
        drag.pointer = position;

        let kind = drag.material.kind;
        let seconds = drag.material.seconds;

        self.gesture = Some(Gesture::Material(drag));
        self.drop_at(position, kind, seconds, cx);
        cx.notify();
    }

    pub(super) fn material_end(&mut self, drag: MaterialDrag, position: Point<Pixels>, cancel: bool, cx: &mut Context<Self>) {
        if !drag.started {
            // 点击：视频与图片接在主轨末尾，其余放到播放头处
            let material = drag.material.material();
            self.store.update(cx, |store, cx| store.insert_material(&material, None, cx));
            return;
        }

        let target = if cancel { None } else { self.drop_at(position, drag.material.kind, drag.material.seconds, cx) };

        self.incoming = None;

        if let Some(target) = target {
            let material = drag.material.material();
            self.store.update(cx, |store, cx| store.insert_material(&material, Some(&target), cx));
        }
    }

    // —— 渲染 ——

    /// 素材栏：宽 232，右侧一条竖分割线，顶部为页签，页签内容纵向滚动
    pub(super) fn render_material_panel(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _ = window;

        let tabs = [
            (MaterialTab::Media, "type-video", "agent.editing.tabMedia"),
            (MaterialTab::Audio, "music", "agent.editing.tabAudio"),
            (MaterialTab::Effects, "transition", "agent.editing.tabEffects"),
            (MaterialTab::Text, "text", "agent.editing.tabText"),
        ];

        let tab_row = div().h_flex().flex_none().gap_1().px_4().pb_3().children(tabs.into_iter().map(|(tab, name, label)| {
            let active = self.tab == tab;

            div()
                .id(SharedString::from(format!("material-tab-{name}")))
                .h(px(32.))
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(active, |button| button.bg(p.primary))
                .when(!active, |button| button.hover(move |style| style.bg(p.surface_hover)))
                .child(icon(name, 16, if active { p.inverse } else { p.secondary }))
                .tip(t(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;

                    if tab == MaterialTab::Audio {
                        this.store.update(cx, |store, cx| store.load_audios(cx));
                    }

                    cx.notify();
                }))
        }));

        let body = match self.tab {
            MaterialTab::Media => self.media_tab(p, cx),
            MaterialTab::Audio => self.audio_tab(p, cx),
            MaterialTab::Effects => self.effects_tab(p, cx),
            MaterialTab::Text => self.text_tab(p, cx),
        };

        div()
            .id("material-panel")
            .v_flex()
            .w(px(232.))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(p.alpha2)
            .child(tab_row)
            .child(
                div()
                    .id("material-scroll")
                    .track_scroll(&self.material_scroll)
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_4()
                    .child(body),
            )
            .into_any_element()
    }

    fn pick_file(&self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };

            let _ = this.update(cx, |this, cx| this.store.update(cx, |store, cx| store.upload_material(path, cx)));
        })
        .detach();
    }

    fn media_tab(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ratio = self.scope_ratio(cx);
        let height = ((104.0 / ratio / 8.0).round() * 8.0).max(40.0);
        let materials = self.video_materials(cx);
        let held = match self.gesture.as_ref() {
            Some(Gesture::Material(drag)) if drag.started => Some(drag.material.key.clone()),
            _ => None,
        };
        let uploading = self.store.read(cx).editing.uploading;

        let mut cards: Vec<AnyElement> = Vec::new();

        for material in materials {
            cards.push(self.material_card(material, height, held.as_deref(), p, cx));
        }

        for index in 0..uploading {
            cards.push(
                div()
                    .id(SharedString::from(format!("uploading-{index}")))
                    .h(px(height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .child(icon("sync", 20, p.tertiary))
                    .into_any_element(),
            );
        }

        cards.push(
            div()
                .id("material-add")
                .relative()
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_dashed()
                .border_color(p.border)
                .bg(p.surface)
                .cursor_pointer()
                .hover(move |style| style.bg(p.surface_hover))
                .child(icon("plus", 20, p.border_strong))
                .child(self.measure("material-add"))
                .tip(t("agent.editing.add"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |store, cx| store.load_library_media(cx));
                    let options =
                        vec![(t("agent.editing.fromLibrary"), "library".to_owned()), (t("agent.editing.upload"), "upload".to_owned())];
                    let choice = Choice {
                        anchor: "material-add".to_owned(),
                        options,
                        current: String::new(),
                        on_pick: std::rc::Rc::new(|this, value, cx| match value {
                            "upload" => this.pick_file(cx),
                            _ => this.show_library(cx),
                        }),
                    };

                    this.menu = Some(Menu::Choice(choice));
                    cx.notify();
                }))
                .into_any_element(),
        );

        div().id("material-grid").grid().grid_cols(2).gap_2().children(cards).into_any_element()
    }

    /// 资源库里的视频与图片：列成菜单，选中后加入时间线
    fn show_library(&mut self, cx: &mut Context<Self>) {
        let items = self.store.read(cx).editing.library_media.clone();
        let options: Vec<(String, String)> = items
            .iter()
            .map(|upload| (if upload.title.is_empty() { upload.output.id.clone() } else { upload.title.clone() }, upload.output.id.clone()))
            .collect();

        if options.is_empty() {
            return;
        }

        let choice = Choice {
            anchor: "material-add".to_owned(),
            options,
            current: String::new(),
            on_pick: std::rc::Rc::new(move |this, value, cx| {
                let Some(upload) = items.iter().find(|upload| upload.output.id == value) else { return };
                let video = upload.output.kind == shotpoet_core::api::library::MediaKind::Video;
                let material = Material {
                    kind: if video { MaterialKind::Video } else { MaterialKind::Image },
                    item: if video {
                        Item { upload: Some(value.to_owned()), source_in: Some(0.0), ..Item::default() }
                    } else {
                        Item { upload: Some(value.to_owned()), duration: Some(3.0), ..Item::default() }
                    },
                    seconds: upload.output.duration as f64,
                };

                this.store.update(cx, |store, cx| store.insert_material(&material, None, cx));
            }),
        };

        cx.defer(move |cx| {
            let _ = cx;
        });

        self.menu = Some(Menu::Choice(choice));
        cx.notify();
    }

    fn material_card(&mut self, material: MaterialView, height: f32, held: Option<&str>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let silent = material.kind == MaterialKind::Video
            && match material.file.as_deref() {
                Some(file) => self.media_info(file, cx).is_some_and(|info| !info.has_audio),
                None => false,
            };
        let image = material.poster.as_deref().and_then(|path| self.store.read(cx).images.get(path));
        let key = material.key.clone();
        let hold = held == Some(material.key.as_str());
        let bounds_key = format!("material:{key}");
        let overlay_material = material.material();
        let tags: Vec<String> = [material.badge.clone(), material.version.clone()].into_iter().flatten().collect();
        let dragged = material.clone();
        let group = SharedString::from(format!("card-{key}"));

        div()
            .id(SharedString::from(format!("material-{key}")))
            .group(group.clone())
            .relative()
            .h(px(height))
            .overflow_hidden()
            .rounded(px(8.))
            .bg(p.surface_hover)
            .cursor_pointer()
            .when(hold, |card| card.opacity(0.4))
            .child(self.measure(&bounds_key))
            .when_some(
                match image {
                    Some(Thumb::Ready(image)) => Some(image),
                    _ => None,
                },
                |card, image| card.child(img(ImageSource::Image(image)).absolute().size_full().object_fit(ObjectFit::Cover)),
            )
            .child(div().absolute().left_0().right_0().bottom_0().h(relative(0.7)).bg(linear_gradient(
                180.,
                linear_color_stop(Rgba { r: 0., g: 0., b: 0., a: 0. }, 0.),
                linear_color_stop(Rgba { r: 0., g: 0., b: 0., a: 0.56 }, 1.),
            )))
            .when(!tags.is_empty() || silent, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .left(px(6.))
                        .h_flex()
                        .gap_1()
                        .children(
                            tags.into_iter()
                                .map(|tag| div().px(px(6.)).rounded_full().bg(p.overlay_image).t_label().text_color(p.on_image).child(tag)),
                        )
                        .when(silent, |row| {
                            row.child(
                                div()
                                    .h_flex()
                                    .gap(px(2.))
                                    .px(px(6.))
                                    .rounded_full()
                                    .bg(p.overlay_image)
                                    .t_label()
                                    .text_color(p.on_image)
                                    .child(sound_icon(true, p.on_image))
                                    .child(t("agent.editing.silent")),
                            )
                        }),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .bottom(px(8.))
                    .h_flex()
                    .items_end()
                    .justify_between()
                    .gap_1()
                    .text_color(p.on_image)
                    .child(div().min_w_0().t_caption_strong().max_h(px(32.)).overflow_hidden().child(material.label.clone()))
                    .when(material.seconds > 0.0, |row| row.child(div().flex_none().t_caption().child(duration_label(material.seconds)))),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.)
                    .group_hover(group.clone(), |style| style.opacity(1.))
                    .child(
                        div()
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(p.overlay_image)
                            .child(icon("plus", 16, p.on_image)),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("overlay-{key}")))
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(p.overlay_image)
                    .opacity(0.)
                    .group_hover(group, |style| style.opacity(1.))
                    .child(icon("layers", 14, p.on_image))
                    .tip(t("agent.editing.addOverlay"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let material = overlay_material.clone();
                        this.store.update(cx, |store, cx| store.add_overlay(&material, cx));
                    })),
            )
            .tip(t_with("agent.editing.addMaterial", &[("name", material.label.clone())]))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if let Some(bounds) = this.bounds_of(&bounds_key) {
                        this.material_down(dragged.clone(), event.position, bounds, cx);
                    }
                }),
            )
            .into_any_element()
    }

    fn audio_tab(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let materials = self.audio_materials(cx);
        let uploading = self.store.read(cx).editing.uploading;
        let held = match self.gesture.as_ref() {
            Some(Gesture::Material(drag)) if drag.started => Some(drag.material.key.clone()),
            _ => None,
        };
        let empty = materials.is_empty() && uploading == 0;

        div()
            .v_flex()
            .gap_1()
            .children(materials.into_iter().map(|material| {
                let key = material.key.clone();
                let bounds_key = format!("material:{key}");
                let hold = held.as_deref() == Some(key.as_str());
                let dragged = material.clone();

                div()
                    .id(SharedString::from(format!("audio-{key}")))
                    .relative()
                    .h_flex()
                    .h(px(40.))
                    .flex_none()
                    .gap_2()
                    .px_2()
                    .items_center()
                    .rounded(px(12.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover))
                    .when(hold, |row| row.opacity(0.4))
                    .child(self.measure(&bounds_key))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(p.surface_hover)
                            .child(icon("music", 16, p.secondary)),
                    )
                    .child(div().flex_1().min_w_0().truncate().t_caption().text_color(p.primary).child(material.label.clone()))
                    .when(material.seconds > 0.0, |row| {
                        row.child(div().flex_none().t_caption().text_color(p.tertiary).child(duration_label(material.seconds)))
                    })
                    .tip(t_with("agent.editing.addMaterial", &[("name", material.label.clone())]))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if let Some(bounds) = this.bounds_of(&bounds_key) {
                                this.material_down(dragged.clone(), event.position, bounds, cx);
                            }
                        }),
                    )
            }))
            .children((0..uploading).map(|index| {
                div()
                    .id(SharedString::from(format!("audio-uploading-{index}")))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .bg(p.surface_hover)
                    .child(icon("sync", 16, p.tertiary))
            }))
            .when(empty, |column| column.child(div().px_2().py_3().t_caption().text_color(p.tertiary).child(t("agent.editing.noAudio"))))
            .child(
                div()
                    .id("upload-audio")
                    .mt_1()
                    .h_flex()
                    .h(px(40.))
                    .flex_none()
                    .gap_2()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .border_1()
                    .border_dashed()
                    .border_color(p.border)
                    .t_caption()
                    .text_color(p.secondary)
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover).text_color(p.primary))
                    .child(icon("upload", 16, p.secondary))
                    .child(t("agent.editing.uploadAudio"))
                    .on_click(cx.listener(|this, _, _, cx| this.pick_file(cx))),
            )
            .into_any_element()
    }

    /// 拖动中的素材浮层：按卡片的大小跟随指针
    pub(super) fn material_ghost(&self, p: Palette, cx: &App) -> Option<AnyElement> {
        let Some(Gesture::Material(drag)) =
            self.gesture.as_ref().filter(|gesture| matches!(gesture, Gesture::Material(drag) if drag.started))
        else {
            return None;
        };
        let root = self.bounds_of("editing-root").map_or(point(px(0.), px(0.)), |bounds| bounds.origin);
        let left = drag.pointer.x - drag.grab.x - root.x;
        let top = drag.pointer.y - drag.grab.y - root.y;
        let image = drag.material.poster.as_deref().and_then(|path| self.store.read(cx).images.get(path));

        Some(
            div()
                .absolute()
                .left(left)
                .top(top)
                .w(drag.size.width)
                .h(drag.size.height)
                .overflow_hidden()
                .rounded(px(8.))
                .bg(p.surface_hover)
                .opacity(0.9)
                .shadow(p.popover())
                .when_some(
                    match image {
                        Some(Thumb::Ready(image)) => Some(image),
                        _ => None,
                    },
                    |ghost, image| ghost.child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover)),
                )
                .into_any_element(),
        )
    }
}
