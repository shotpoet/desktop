//! 素材面板：七个页签与左侧分栏，素材与音频的列表，以及把素材拖进时间轴

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{Item, Material, MaterialKind, SourceKind};

use super::bar::Action;
use super::timeline::duration_label;
use super::widgets::{Tip as _, small_tool, soft_button};
use super::{EditingStage, Gesture, MaterialTab, panel};
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::store::editing::library::{LibraryFile, library_preview};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween, page};
use crate::ui::{button, icon};

/// 每次多列出的数量
pub(super) const PAGE: usize = 40;
/// 左侧分栏的宽度
const SIDE: f32 = 90.;

/// 素材的排序
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MaterialSort {
    Newest,
    Name,
    Length,
}

/// 素材栏里的一项：`poster` 为预览图地址，`item` 为加入时间线时的片段（不含标识）
#[derive(Clone)]
pub struct MaterialView {
    pub key: String,
    pub label: String,
    pub badge: Option<String>,
    pub version: Option<String>,
    pub kind: MaterialKind,
    pub poster: Option<String>,
    pub seconds: f64,
    pub item: Item,
}

impl MaterialView {
    fn of_file(file: &LibraryFile) -> Self {
        let output = &file.file.output;
        let video = output.kind == "video";
        let id = Some(output.id.clone());

        Self {
            key: output.id.clone(),
            label: file.file.display_name().to_owned(),
            badge: None,
            version: None,
            kind: if video { MaterialKind::Video } else { MaterialKind::Image },
            poster: library_preview(&file.file),
            seconds: output.duration,
            item: if video {
                Item { upload: id, source_in: Some(0.0), ..Item::default() }
            } else {
                Item { upload: id, duration: Some(3.0), ..Item::default() }
            },
        }
    }

    fn used(&self, files: &HashSet<String>) -> bool {
        [&self.item.upload, &self.item.media].into_iter().flatten().any(|id| files.contains(id))
    }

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

impl EditingStage {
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
                    seconds: source.duration,
                    item: Item { shot: Some(shot.key.clone()), media: Some(media.key.clone()), source_in: Some(0.0), ..Item::default() },
                });
            }
        }

        out
    }

    /// 我的音频：资源库里上传的音频
    fn uploaded_audios(&self, cx: &App) -> Vec<MaterialView> {
        self.store
            .read(cx)
            .editing
            .audios
            .iter()
            .map(|upload| MaterialView {
                key: upload.output.id.clone(),
                label: upload.display_name().to_owned(),
                badge: None,
                version: None,
                kind: MaterialKind::Audio,
                poster: None,
                seconds: upload.output.duration as f64,
                item: Item { upload: Some(upload.output.id.clone()), source_in: Some(0.0), ..Item::default() },
            })
            .collect()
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
        if cancel {
            self.incoming = None;
            return;
        }

        if !drag.started {
            // 点击：视频与图片接在主轨末尾，其余放到播放头处
            let material = drag.material.material();
            self.store.update(cx, |store, cx| store.insert_material(&material, None, cx));
            return;
        }

        let target = self.drop_at(position, drag.material.kind, drag.material.seconds, cx);

        self.incoming = None;

        if let Some(target) = target {
            let material = drag.material.material();
            self.store.update(cx, |store, cx| store.insert_material(&material, Some(&target), cx));
        }
    }

    // —— 渲染 ——

    /// 当前页签选中的分栏
    pub(super) fn side(&self) -> usize {
        self.sides.get(&self.tab).copied().unwrap_or(0)
    }

    /// 切换到某个页签
    pub(super) fn show_tab(&mut self, tab: MaterialTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.reset_listing();
        self.load_side(cx);
        cx.notify();
    }

    /// 列表内容变化后从第一页开始
    pub(super) fn reset_listing(&mut self) {
        self.listed = PAGE;
        self.material_scroll.set_offset(point(px(0.), px(0.)));
    }

    /// 读取当前分栏的内容
    fn load_side(&mut self, cx: &mut Context<Self>) {
        match (self.tab, self.side()) {
            (MaterialTab::Audio, _) => self.store.update(cx, |store, cx| store.load_audios(cx)),
            (MaterialTab::Media, side) if side > 0 && !self.store.read(cx).editing.library.loaded => {
                self.store.update(cx, |store, cx| store.load_media_library(cx));
            }
            _ => {}
        }
    }

    /// 素材面板：上方七个页签，左侧分栏，右侧为内容
    pub(super) fn render_material_panel(&mut self, width: f32, p: Palette, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        const TABS: [(MaterialTab, &str, &str); 7] = [
            (MaterialTab::Media, "film", "desktop.cut.tabs.media"),
            (MaterialTab::Audio, "music-note", "desktop.cut.tabs.audio"),
            (MaterialTab::Text, "text", "desktop.cut.tabs.text"),
            (MaterialTab::Subtitle, "subtitle", "desktop.cut.tabs.subtitle"),
            (MaterialTab::Transition, "transition-right", "desktop.cut.tabs.transition"),
            (MaterialTab::Effect, "wand-sparkles", "desktop.cut.tabs.effect"),
            (MaterialTab::Adjust, "sliders-line", "desktop.cut.tabs.adjust"),
        ];

        let selected = TABS.iter().position(|(tab, _, _)| *tab == self.tab).unwrap_or(0);
        let tabs = div()
            .relative()
            .h_flex()
            .h(px(48.))
            .flex_none()
            .px(px(6.))
            .border_b_1()
            .border_color(p.border)
            .children(TABS.iter().enumerate().map(|(index, (tab, glyph, label))| {
                let (tab, color) = (*tab, if index == selected { p.accent } else { p.secondary });

                div()
                    .id(SharedString::from(format!("material-tab-{index}")))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .cursor_pointer()
                    .hover(|tab| tab.opacity(0.8))
                    .child(icon(glyph, 18, color))
                    .child(
                        div()
                            .max_w_full()
                            .px(px(2.))
                            .truncate()
                            .t_tag()
                            .line_height(px(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(t(label)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
            }))
            .child(Marker { index: selected, count: TABS.len() });

        let sides = self.side_labels(cx);
        let side = self.side().min(sides.len().saturating_sub(1));
        let inner = width - SIDE - 3.;
        let body = match self.tab {
            MaterialTab::Media => self.media_tab(side, inner, p, cx),
            MaterialTab::Audio => self.audio_tab(side, p, cx),
            MaterialTab::Text => self.text_tab(side, p, cx),
            MaterialTab::Subtitle => self.subtitle_tab(side, p, cx),
            MaterialTab::Transition => self.transition_tab(side, p, cx),
            MaterialTab::Effect => self.effect_tab(side, p, cx),
            MaterialTab::Adjust => self.adjust_tab(side, p, cx),
        };
        let tools = matches!(self.tab, MaterialTab::Media | MaterialTab::Audio).then(|| self.material_tools(p, cx));
        let tooled = tools.is_some();
        let content = div().v_flex().size_full().children(tools).child(
            div()
                .id("material-scroll")
                .track_scroll(&self.material_scroll)
                .v_flex()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pl(px(12.))
                .pr(px(10.))
                .pt(px(if tooled { 16. } else { 12. }))
                .pb(px(12.))
                .on_scroll(cx.listener(|this, _, _, cx| this.list_more(cx)))
                .child(body),
        );

        panel(p)
            .w(px(width))
            .h_full()
            .flex_none()
            .rounded(px(16.))
            .v_flex()
            .child(tabs)
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("material-sides")
                            .w(px(SIDE))
                            .h_full()
                            .flex_none()
                            .p(px(7.))
                            .pt(px(8.))
                            .border_r_1()
                            .border_color(p.border)
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .relative()
                                    .v_flex()
                                    .gap(px(4.))
                                    .when(!sides.is_empty(), |rail| rail.child(Rail { tab: selected, index: side }))
                                    .children(sides.into_iter().enumerate().map(|(index, label)| {
                                        let active = index == side;

                                        div()
                                            .id(index)
                                            .relative()
                                            .h(px(32.))
                                            .px(px(4.))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(8.))
                                            .map(|item| if active { item.t_caption_strong() } else { item.t_caption() })
                                            .text_color(if active { p.primary } else { p.secondary })
                                            .cursor_pointer()
                                            .hover(move |item| item.text_color(p.primary))
                                            .child(div().min_w_0().truncate().child(label.clone()))
                                            .when(label.chars().count() > 5, |item| item.tip(label))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.sides.insert(this.tab, index);
                                                this.reset_listing();
                                                this.load_side(cx);
                                                cx.notify();
                                            }))
                                    })),
                            ),
                    )
                    .child(
                        div().flex_1().min_w_0().h_full().child(page(SharedString::from(format!("material-{selected}-{side}")), content)),
                    ),
            )
            .into_any_element()
    }

    /// 当前页签的分栏名称
    fn side_labels(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let keys: &[&str] = match self.tab {
            MaterialTab::Media => &["project", "local", "library", "favorites"],
            MaterialTab::Audio => &["projectAudio", "myAudio"],
            MaterialTab::Text => &["presets", "openings"],
            MaterialTab::Subtitle => &["generate", "files"],
            _ => return self.pack_sides(cx),
        };

        keys.iter().map(|key| t(&format!("desktop.cut.side.{key}"))).collect()
    }

    /// 导入、搜索、排序与显示方式
    fn material_tools(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let listing = self.listing;
        let focus = self.search.clone();

        div()
            .h_flex()
            .flex_none()
            .items_center()
            .pt(px(12.))
            .px(px(12.))
            .gap(px(8.))
            .child(
                soft_button("material-import", Some("plus"), t("desktop.cut.import"), true, p)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_file(cx))),
            )
            .child(
                div()
                    .id("material-search")
                    .h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .pl(px(8.))
                    .items_center()
                    .rounded(px(8.))
                    .bg(p.background)
                    .t_caption()
                    .cursor(CursorStyle::IBeam)
                    .on_click(move |_, window, cx| focus.update(cx, |state, cx| state.focus(window, cx)))
                    .child(icon("search", 16, p.tertiary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .ml(px(-4.))
                            .child(Input::new(&self.search).appearance(false).bordered(false).focus_bordered(false).text_size(px(12.))),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .gap(px(4.))
                    .child(
                        small_tool("material-sort", "sort", t("desktop.cut.sort"), p)
                            .relative()
                            .child(self.measure("material-sort"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let sorts = [
                                    (MaterialSort::Newest, "time", "desktop.cut.sorts.newest"),
                                    (MaterialSort::Name, "text", "desktop.cut.sorts.name"),
                                    (MaterialSort::Length, "film", "desktop.cut.sorts.length"),
                                ];
                                let rows = sorts.map(|(sort, glyph, label)| {
                                    Action::new(glyph, t(label), move |this, _, _| {
                                        this.sort = sort;
                                        this.reset_listing();
                                    })
                                    .checked(this.sort == sort)
                                });

                                this.open_actions("material-sort", 180., rows.into(), cx);
                            })),
                    )
                    .child(
                        small_tool(
                            "material-view",
                            if listing { "view-list" } else { "grid-view" },
                            t(if listing { "desktop.cut.list" } else { "desktop.cut.grid" }),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.listing = !this.listing;
                            cx.notify();
                        })),
                    ),
            )
    }

    /// 滚动到接近底部时再列出一页
    fn list_more(&mut self, cx: &mut Context<Self>) {
        if self.material_scroll.max_offset().y + self.material_scroll.offset().y < px(240.) {
            let total = self.store.read(cx).editing.library.items.len();

            if self.listed < total {
                self.listed += PAGE;
                cx.notify();
            }
        }
    }

    /// 按搜索内容筛选并排序
    fn arrange(&self, mut items: Vec<MaterialView>, cx: &App) -> Vec<MaterialView> {
        let query = self.search.read(cx).value().trim().to_lowercase();

        if !query.is_empty() {
            items.retain(|item| item.label.to_lowercase().contains(&query));
        }

        match self.sort {
            MaterialSort::Newest => {}
            MaterialSort::Name => items.sort_by_cached_key(|item| item.label.to_lowercase()),
            MaterialSort::Length => items.sort_by(|a, b| b.seconds.total_cmp(&a.seconds)),
        }

        items
    }

    fn pick_file(&self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        let cut = self.store.read(cx).open_cut_id();

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };

            let _ = this.update(cx, |this, cx| this.store.update(cx, |store, cx| store.upload_material(path, cut, cx)));
        })
        .detach();
    }

    /// 素材页：项目素材、本地导入、资产库与我的收藏
    fn media_tab(&mut self, side: usize, width: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (uploading, loading, failed) = {
            let editing = &self.store.read(cx).editing;

            (editing.uploading, editing.library.loading, editing.library.failed)
        };
        let materials = if side == 0 {
            self.video_materials(cx)
        } else {
            let library = &self.store.read(cx).editing.library;

            library
                .items
                .iter()
                .filter(|item| match side {
                    1 => item.uploaded,
                    3 => item.favorite,
                    _ => true,
                })
                .map(MaterialView::of_file)
                .collect()
        };
        let mut materials = self.arrange(materials, cx);

        if materials.is_empty() && uploading == 0 {
            if failed && side > 0 {
                return hint(t("desktop.cut.loadFailed"), p)
                    .child(
                        button::outline("reload-library", t("common.retry"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.load_media_library(cx)))),
                    )
                    .into_any_element();
            }

            let label = match side {
                _ if !self.search.read(cx).value().trim().is_empty() => "desktop.cut.noMatch",
                _ if loading && side > 0 => "common.loading",
                0 => "desktop.cut.emptyProject",
                3 => "desktop.cut.emptyFavorites",
                _ => "desktop.cut.emptyLibrary",
            };

            return hint(t(label), p).into_any_element();
        }

        if side > 0 {
            materials.truncate(self.listed);
        }

        // 列出的素材还没有读取预览图时在绘制之后读取
        let missing: Vec<String> = {
            let images = &self.store.read(cx).images;

            materials.iter().filter_map(|item| item.poster.clone()).filter(|path| images.get(path).is_none()).collect()
        };

        if !missing.is_empty() {
            let store = self.store.clone();

            cx.defer(move |cx| {
                store.update(cx, |store, cx| {
                    for path in missing {
                        store.load_image(&path, cx);
                    }
                })
            });
        }

        let held = match self.gesture.as_ref() {
            Some(Gesture::Material(drag)) if drag.started => Some(drag.material.key.clone()),
            _ => None,
        };
        let used = Self::used_files(&self.snapshot(cx).0);
        let columns = if width - 22. >= 290. { 3 } else { 2 };
        let cell = ((width - 22. - 8. * (columns - 1) as f32) / columns as f32).floor();
        let size = if self.listing { size(px(64.), px(36.)) } else { size(px(cell), px((cell * 58. / 105.).round())) };
        let waiting = (0..uploading).map(|index| {
            div()
                .id(SharedString::from(format!("uploading-{index}")))
                .w(size.width)
                .h(size.height)
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(p.surface_hover)
                .child(icon("progress-ring", 16, p.secondary).with_animation(
                    SharedString::from(format!("uploading-spin-{index}")),
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |ring, delta| ring.with_transformation(Transformation::rotate(percentage(delta))),
                ))
                .into_any_element()
        });
        let mut cards: Vec<AnyElement> = waiting.collect();

        for material in materials {
            let used = material.used(&used);

            cards.push(self.material_card(material, size, used, held.as_deref(), p, cx));
        }

        if self.listing {
            div().id("material-list").v_flex().gap(px(4.)).children(cards).into_any_element()
        } else {
            div().id("material-grid").h_flex().flex_wrap().items_start().gap_x(px(8.)).gap_y(px(10.)).children(cards).into_any_element()
        }
    }

    /// 素材：16:9 画面，左上为「已用」，右下为时长，名称在下方；列表中画面在左、名称与时长在右
    fn material_card(
        &mut self,
        material: MaterialView,
        size: Size<Pixels>,
        used: bool,
        held: Option<&str>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let silent = material.kind == MaterialKind::Video
            && material.item.media.is_some()
            && match super::media::file_of(self.store.read(cx), &material.item) {
                Some(file) => self.media_info(&file, true, cx).is_some_and(|info| !info.has_audio),
                None => false,
            };
        let image = match material.poster.as_deref().and_then(|path| self.store.read(cx).images.get(path)) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        };
        let listing = self.listing;
        let key = material.key.clone();
        let hold = held == Some(material.key.as_str());
        let bounds_key = format!("material:{key}");
        let overlay_material = material.material();
        let dragged = material.clone();
        let group = SharedString::from(format!("card-{key}"));
        let named = match &material.version {
            Some(version) => format!("{} {version}", material.label),
            None => material.label.clone(),
        };
        let seconds = (material.seconds > 0.0).then(|| duration_label(material.seconds));
        let mark = |label: String| {
            div()
                .h(px(16.))
                .px(px(4.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(rgba(0x0000007A))
                .t_label()
                .text_color(p.on_image)
                .child(label)
        };
        let tags = used.then(|| t("desktop.cut.used")).into_iter().chain(material.badge.clone());

        let picture = div()
            .relative()
            .w(size.width)
            .h(size.height)
            .flex_none()
            .overflow_hidden()
            .rounded(px(8.))
            .bg(p.surface_hover)
            .when(hold, |card| card.opacity(0.4))
            .child(self.measure(&bounds_key))
            .map(|card| match image {
                Some(image) => card.child(
                    img(ImageSource::Image(image))
                        .w(size.width)
                        .h(size.height)
                        .aspect_ratio(f32::from(size.width) / f32::from(size.height))
                        .rounded(px(8.))
                        .object_fit(ObjectFit::Cover),
                ),
                None => card.flex().items_center().justify_center().child(icon(
                    if material.kind == MaterialKind::Image { "type-image" } else { "film" },
                    20,
                    p.tertiary,
                )),
            })
            .when(!listing, |card| {
                card.child(div().absolute().top(px(4.)).left(px(4.)).h_flex().gap(px(4.)).children(tags.map(mark)))
                    .when(seconds.is_some() || silent, |card| {
                        card.child(
                            div()
                                .absolute()
                                .right(px(4.))
                                .bottom(px(4.))
                                .h_flex()
                                .h(px(16.))
                                .px(px(4.))
                                .gap(px(3.))
                                .items_center()
                                .rounded(px(4.))
                                .bg(rgba(0x0000007A))
                                .t_label()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.on_image)
                                .when(silent, |tag| tag.child(icon("sound-off", 10, p.on_image)))
                                .children(seconds.clone()),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("overlay-{key}")))
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(rgba(0x0000007A))
                            .opacity(0.)
                            .group_hover(group.clone(), |style| style.opacity(1.))
                            .child(icon("layers", 14, p.on_image))
                            .tip(t("agent.editing.addOverlay"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let material = overlay_material.clone();
                                this.store.update(cx, |store, cx| store.add_overlay(&material, cx));
                            })),
                    )
            });
        let name = div()
            .min_w_0()
            .truncate()
            .t_caption()
            .text_color(p.secondary)
            .group_hover(group.clone(), move |name| name.text_color(p.primary));

        div()
            .id(SharedString::from(format!("material-{key}")))
            .group(group)
            .cursor_pointer()
            .map(|card| {
                if listing {
                    card.h_flex()
                        .w_full()
                        .h(px(44.))
                        .px(px(4.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(8.))
                        .hover(move |row| row.bg(p.surface_hover))
                        .child(picture)
                        .child(name.flex_1().child(material.label.clone()))
                        .when(used, |row| row.child(div().flex_none().t_tag().text_color(p.tertiary).child(t("desktop.cut.used"))))
                        .children(seconds.map(|seconds| div().flex_none().t_caption().text_color(p.tertiary).child(seconds)))
                } else {
                    card.v_flex().w(size.width).gap(px(4.)).child(picture).child(name.w_full().px(px(2.)).child(material.label.clone()))
                }
            })
            .tip(t_with("agent.editing.addMaterial", &[("name", named)]))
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

    /// 音频页：项目音频与我的音频
    fn audio_tab(&mut self, side: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let materials = if side == 0 { self.canvas_materials(true, cx) } else { self.uploaded_audios(cx) };
        let materials = self.arrange(materials, cx);
        let uploading = self.store.read(cx).editing.uploading;
        let used = Self::used_files(&self.snapshot(cx).0);
        let held = match self.gesture.as_ref() {
            Some(Gesture::Material(drag)) if drag.started => Some(drag.material.key.clone()),
            _ => None,
        };

        if materials.is_empty() && uploading == 0 {
            let searching = !self.search.read(cx).value().trim().is_empty();

            return hint(t(if searching { "desktop.cut.noMatch" } else { "agent.editing.noAudio" }), p).into_any_element();
        }

        div()
            .v_flex()
            .gap(px(4.))
            .children((0..uploading).map(|index| {
                div()
                    .id(SharedString::from(format!("audio-uploading-{index}")))
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .child(icon("sync", 16, p.tertiary))
            }))
            .children(materials.into_iter().map(|material| {
                let key = material.key.clone();
                let bounds_key = format!("material:{key}");
                let hold = held.as_deref() == Some(key.as_str());
                let used = material.used(&used);
                let dragged = material.clone();

                div()
                    .id(SharedString::from(format!("audio-{key}")))
                    .relative()
                    .h_flex()
                    .h(px(44.))
                    .flex_none()
                    .gap(px(10.))
                    .px(px(4.))
                    .items_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover))
                    .when(hold, |row| row.opacity(0.4))
                    .child(self.measure(&bounds_key))
                    .child(
                        div()
                            .size(px(36.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(super::timeline::Tint::Music.tone(p).back)
                            .child(icon("music-note", 18, super::timeline::Tint::Music.tone(p).text)),
                    )
                    .child(div().flex_1().min_w_0().truncate().t_caption().text_color(p.primary).child(material.label.clone()))
                    .when(used, |row| row.child(div().flex_none().t_tag().text_color(p.tertiary).child(t("desktop.cut.used"))))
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

/// 列表为空时的说明
pub(super) fn hint(label: String, p: Palette) -> Div {
    div()
        .v_flex()
        .w_full()
        .items_center()
        .gap(px(12.))
        .py(px(48.))
        .px(px(12.))
        .t_caption()
        .text_center()
        .text_color(p.tertiary)
        .child(div().w_full().child(label))
}

/// 页签下方的下划线：28 x 2，切换时滑到目标页签
#[derive(IntoElement)]
struct Marker {
    index: usize,
    count: usize,
}

impl RenderOnce for Marker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let at = element_tween(window, cx, "material-marker", self.index as f32, 320, cubic_out);

        div().absolute().left(px(6.)).right(px(6.)).bottom_0().h(px(2.)).child(
            div().absolute().left(relative((at + 0.5) / self.count as f32)).ml(px(-14.)).w(px(28.)).h(px(2.)).rounded_full().bg(p.accent),
        )
    }
}

/// 分栏选中项的底：切换时滑到目标项
#[derive(IntoElement)]
struct Rail {
    tab: usize,
    index: usize,
}

impl RenderOnce for Rail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let at = element_tween(window, cx, SharedString::from(format!("rail-{}", self.tab)), self.index as f32, 320, cubic_out);

        div().absolute().left_0().right_0().top(px(36. * at)).h(px(32.)).rounded(px(8.)).bg(super::widgets::raised(p))
    }
}
