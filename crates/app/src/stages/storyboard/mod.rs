//! 故事板阶段：卡头（同步、生成范围、段落设置锁定、视频模型与参数、全部生成）、分集条、段落缩略图条与各段落的详情块

mod block;
mod fit;
mod header;
pub(crate) mod kit;
mod layout;
pub(crate) mod logic;
pub(crate) mod player;
mod prompt;
mod strips;
mod video;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use self::block::SegmentBlock;
use self::fit::Measure;
use self::kit::modal_layer;
use self::logic::*;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, StoreEvent};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{icon, motion::cubic_out};

/// 卡头的下拉
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuId {
    Scope,
    Model,
    Params,
}

/// 待确认的删除
#[derive(Clone, Debug)]
enum Confirm {
    Episode { key: String, tag: String, shots: usize },
    Segment { key: String, label: String },
}

/// 拖动排序的项：`index` 之外的信息只用来画拖动时跟随指针的缩略
#[derive(Clone)]
pub struct DragItem {
    pub kind: DragKind,
    pub key: String,
    pub label: String,
    pub image: Option<ImageSource>,
    pub size: (f32, f32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DragKind {
    Episode,
    Segment,
}

struct DragGhost {
    item: DragItem,
    palette: Palette,
}

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let (width, height) = self.item.size;
        let episode = self.item.kind == DragKind::Episode;

        div()
            .w(px(width))
            .h(px(height))
            .rounded(px(if episode { 18. } else { 6. }))
            .overflow_hidden()
            .shadow(p.dialog())
            .bg(if episode { p.background } else { p.surface_hover })
            .text_color(p.primary)
            .t_body_strong()
            .font_weight(FontWeight::SEMIBOLD)
            .when_some(self.item.image.clone(), |el, source| el.child(img(source).size_full().object_fit(ObjectFit::Cover)))
            .child(div().absolute().top(px(6.)).left(px(6.)).child(self.item.label.clone()))
    }
}

/// 段落定位。首帧挂载目标详情块，后续帧按实际布局滚动
struct Jump {
    key: String,
    origin: Option<Pixels>,
    started: Option<Instant>,
}

pub struct StoryboardStage {
    pub(super) store: Entity<AppStore>,
    pub(super) scroll: ScrollHandle,
    pub(super) ep_scroll: ScrollHandle,
    pub(super) seg_scroll: ScrollHandle,
    selected: Option<String>,
    picks: HashMap<String, String>,
    pub(super) scope: String,
    blocks: HashMap<String, Entity<SegmentBlock>>,
    pub(super) menu: Option<MenuId>,
    pub(super) closed: Option<(MenuId, Instant)>,
    confirm: Option<Confirm>,
    /// 拖动中的预览位置：项的标识与它此刻要放到的位置（在其余项中的序号）
    pub(super) drag: Option<(DragKind, String, usize)>,
    jump: Option<Jump>,
    last_scroll: Option<(String, Pixels)>,
    revealed: String,
    last_version: Option<i64>,
    body: Measure,
    focus: Option<String>,
    focus_handle: FocusHandle,
    heights: block::Heights,
    /// 段落缩略图条：有焦点时左右键、Home、End 切换段落
    pub(super) strip_focus: FocusHandle,
    /// 定位到的段落的高亮：段落标识与开始时间
    flash: Option<(String, Instant)>,
}

impl StoryboardStage {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            let version = store.read(cx).board.as_ref().map(|board| board.project.version);

            if version != this.last_version {
                this.last_version = version;
                store.update(cx, |store, cx| store.requote(cx));
            }

            cx.notify();
        })
        .detach();

        cx.subscribe(&store, |this, store, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::ProjectChanged) {
                *this = Self::for_project(store, cx);
                cx.notify();
            }
        })
        .detach();

        store.update(cx, |store, cx| store.sb_load_models(cx));
        Self::for_project(store, cx)
    }

    fn for_project(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        Self {
            store,
            scroll: ScrollHandle::new(),
            ep_scroll: ScrollHandle::new(),
            seg_scroll: ScrollHandle::new(),
            selected: None,
            picks: HashMap::new(),
            scope: "all".to_owned(),
            blocks: HashMap::new(),
            menu: None,
            closed: None,
            confirm: None,
            drag: None,
            jump: None,
            last_scroll: None,
            revealed: String::new(),
            last_version: None,
            body: Measure::default(),
            focus: None,
            focus_handle: cx.focus_handle(),
            heights: Default::default(),
            strip_focus: cx.focus_handle(),
            flash: None,
        }
    }

    pub(super) fn open_asset(&mut self, key: &str, cx: &mut Context<Self>) {
        cx.emit(super::StageEvent::OpenAsset { key: key.to_owned(), version: None, edit: false });
    }

    pub(super) fn toggle_menu(&mut self, menu: MenuId, cx: &mut Context<Self>) {
        if self.menu == Some(menu) {
            self.menu = None;
        } else if self.closed.is_some_and(|(id, at)| id == menu && at.elapsed() < Duration::from_millis(250)) {
            self.closed = None;
        } else {
            self.menu = Some(menu);
        }

        cx.notify();
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            self.closed = Some((menu, Instant::now()));
            cx.notify();
        }
    }

    /// 当前集：选中的集不存在时为第一集
    fn current_episode(&self, episodes: &[shotpoet_core::agent::Episode]) -> String {
        self.selected
            .clone()
            .filter(|key| episodes.iter().any(|episode| &episode.key == key))
            .or_else(|| episodes.first().map(|episode| episode.key.clone()))
            .unwrap_or_default()
    }

    /// 缩略图条吸顶时的高度：条带的上下各 16 加格子 112
    pub(super) const STRIP_HEIGHT: f32 = 144.;

    fn jump(&mut self, key: String, smooth: bool, cx: &mut Context<Self>) {
        self.jump = Some(Jump { key, origin: None, started: (smooth && !cx.reduce_motion()).then(Instant::now) });
        cx.notify();
    }

    /// 详情块的顶边对齐吸顶的缩略图条下沿，滚不到时停在最底
    fn advance_jump(&mut self, index: usize, window: &Window) {
        let Some(jump) = &mut self.jump else { return };
        let offset = self.scroll.offset();
        let Some(origin) = jump.origin else {
            jump.origin = Some(-offset.y);
            window.request_animation_frame();
            return;
        };

        // 内容依次为分集条、缩略图条占位、各段落详情块
        let Some(bounds) = self.scroll.bounds_for_item(index + 2) else {
            self.jump = None;
            return;
        };
        let top = bounds.top() - self.scroll.bounds().top() - px(Self::STRIP_HEIGHT);
        let target = top.clamp(px(0.), self.scroll.max_offset().y);
        let progress = jump.started.map_or(1., |start| start.elapsed().as_secs_f32() / 0.3);

        if progress < 1. && (target - origin).abs() >= px(1.) {
            let y = origin + (target - origin) * cubic_out(progress);
            self.scroll.set_offset(point(offset.x, -y));
            window.request_animation_frame();
        } else {
            self.scroll.set_offset(point(offset.x, -target));
            self.jump = None;
        }
    }

    /// 键盘切换段落：左右键选相邻的，Home 与 End 选两端的
    pub(super) fn strip_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let (episode, keys) = {
            let store = self.store.read(cx);
            let Some(board) = store.board.as_ref() else { return };
            let mut episodes = board.episodes.clone();

            episodes.sort_by_key(|episode| episode.number);

            let episode = self.current_episode(&episodes);
            let mut shots: Vec<&shotpoet_core::agent::Shot> = board.shots.iter().filter(|shot| shot.episode == episode).collect();

            shots.sort_by_key(|shot| shot.number);

            (episode, shots.iter().map(|shot| shot.key.clone()).collect::<Vec<String>>())
        };

        if keys.is_empty() || self.drag.is_some() {
            return;
        }

        let picked = self.jump.as_ref().map(|jump| &jump.key).or_else(|| self.picks.get(&episode));
        let current = picked.and_then(|picked| keys.iter().position(|key| key == picked)).unwrap_or(0);
        let target = match key {
            "left" => current.saturating_sub(1),
            "right" => (current + 1).min(keys.len() - 1),
            "home" => 0,
            "end" => keys.len() - 1,
            _ => return,
        };

        if target != current {
            self.jump(keys[target].clone(), true, cx);
        }
    }

    /// 选中的缩略图跟随可见的段落：顶边越过缩略图条下沿（留 24）的最后一个段落，滚到底时为最后一个
    fn follow_scroll(&mut self, episode: &str, shots: &[shotpoet_core::agent::Shot]) {
        if shots.is_empty() {
            return;
        }

        let viewport = self.scroll.bounds();
        let offset = self.scroll.offset();
        let top = -offset.y;
        let line = top + px(Self::STRIP_HEIGHT + 24.);
        let at_end = top > px(0.) && top + viewport.size.height >= viewport.size.height + self.scroll.max_offset().y - px(2.);
        let mut active = None;

        for (index, shot) in shots.iter().enumerate() {
            let Some(bounds) = self.scroll.bounds_for_item(index + 2) else { continue };
            let content_y = bounds.origin.y - viewport.origin.y;

            if content_y <= line {
                active = Some(shot.key.clone());
            }
        }

        let key =
            if at_end { shots.last().map(|shot| shot.key.clone()) } else { active.or_else(|| shots.first().map(|shot| shot.key.clone())) };

        if let Some(key) = key {
            self.picks.insert(episode.to_owned(), key);
        }
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();

        div()
            .size_full()
            .min_h(px(240.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .v_flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().t_body().text_color(p.tertiary).child(t("agent.storyboard.noEpisodes")))
                    .child(
                        div()
                            .id("add-first-episode")
                            .h(px(36.))
                            .pl(px(12.))
                            .pr(px(16.))
                            .h_flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(12.))
                            .bg(p.primary)
                            .text_color(p.inverse)
                            .t_body_strong()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|el| el.opacity(0.88))
                            .child(icon("plus", 16, p.inverse))
                            .child(t("agent.storyboard.addEpisode"))
                            .on_click(cx.listener(|this, _, _, cx| this.insert_episode(0, cx))),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn insert_episode(&mut self, index: usize, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();

        self.store.update(cx, |store, cx| {
            store.sb_insert_episode(
                index,
                move |key, _, cx| {
                    if let Some(key) = key {
                        let _ = this.update(cx, |this, cx| {
                            this.selected = Some(key);
                            cx.notify();
                        });
                    }
                },
                cx,
            )
        });
    }

    pub(super) fn add_segment(&mut self, episode: &str, index: usize, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();

        self.store.update(cx, |store, cx| {
            store.add_segment(
                episode,
                index,
                move |key, _, cx| {
                    if let Some(key) = key {
                        let _ = this.update(cx, |this, cx| {
                            this.focus = Some(key.clone());
                            this.jump(key, false, cx);
                        });
                    }
                },
                cx,
            )
        });
    }

    pub(super) fn ask_delete_segment(&mut self, key: &str, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(shot) = store.board.as_ref().and_then(|board| board.shots.iter().find(|shot| shot.key == key)) else { return };

        self.confirm = Some(Confirm::Segment { key: key.to_owned(), label: shot_label(shot) });
        cx.notify();
    }

    fn do_delete_segment(&mut self, key: &str, cx: &mut Context<Self>) {
        let (episode, neighbor) = {
            let store = self.store.read(cx);
            let Some(board) = store.board.as_ref() else { return };
            let Some(shot) = board.shots.iter().find(|shot| shot.key == key) else { return };
            let mut list: Vec<&shotpoet_core::agent::Shot> = board.shots.iter().filter(|item| item.episode == shot.episode).collect();

            list.sort_by_key(|item| item.number);
            let index = list.iter().position(|item| item.key == key).unwrap_or(0);

            (
                shot.episode.clone(),
                list.get(index + 1).or(index.checked_sub(1).and_then(|before| list.get(before))).map(|item| item.key.clone()),
            )
        };
        let this = cx.entity().downgrade();
        let removed = key.to_owned();

        self.store.update(cx, |store, cx| {
            store.delete_shot(
                key,
                move |ok, _, cx| {
                    if ok {
                        let _ = this.update(cx, |this, cx| {
                            this.blocks.remove(&removed);

                            if this.picks.get(&episode) == Some(&removed) {
                                match neighbor {
                                    Some(next) => this.picks.insert(episode.clone(), next),
                                    None => this.picks.remove(&episode),
                                };
                            }

                            cx.notify();
                        });
                    }
                },
                cx,
            )
        });
    }

    fn do_delete_episode(&mut self, key: &str, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let removed = key.to_owned();

        self.store.update(cx, |store, cx| {
            store.sb_delete_episode(
                key,
                move |ok, _, cx| {
                    if ok {
                        let _ = this.update(cx, |this, cx| {
                            if this.selected.as_deref() == Some(removed.as_str()) {
                                this.selected = None;
                            }
                            if this.scope == removed {
                                this.scope = "all".to_owned();
                            }
                            cx.notify();
                        });
                    }
                },
                cx,
            )
        });
    }

    fn confirm_dialog(&self, window: &Window, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.confirm.clone()?;
        let (title, text, key) = match &confirm {
            Confirm::Episode { tag, shots, key } => (
                t_with("agent.storyboard.deleteEpisodeTitle", &[("episode", tag.clone())]),
                t_with("agent.storyboard.deleteEpisodeText", &[("count", shots.to_string())]),
                key.clone(),
            ),
            Confirm::Segment { label, key } => (
                t_with("agent.storyboard.deleteSegmentTitle", &[("segment", label.clone())]),
                t("agent.storyboard.deleteSegmentText"),
                key.clone(),
            ),
        };
        let close = {
            let this = cx.entity().downgrade();

            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.confirm = None;
                    cx.notify();
                });
            }
        };
        let episode = matches!(confirm, Confirm::Episode { .. });

        let dialog = div()
            .v_flex()
            .w(px(420.))
            .max_w(px(f32::from(window.viewport_size().width) - 32.))
            .p(px(32.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(div().t_title().child(title))
            .child(div().mt(px(12.)).t_body().text_color(p.secondary).child(text))
            .child(
                div()
                    .mt(px(32.))
                    .h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("confirm-cancel")
                            .h(px(36.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .rounded(px(12.))
                            .bg(p.surface)
                            .t_body()
                            .cursor_pointer()
                            .border_1()
                            .border_color(p.border)
                            .hover(|el| el.border_color(p.border_strong))
                            .child(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("confirm-ok")
                            .h(px(36.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .rounded(px(12.))
                            .bg(p.warning)
                            .text_color(p.inverse)
                            .t_body_strong()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|el| el.opacity(0.92))
                            .child(t("agent.storyboard.delete"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = None;

                                if episode {
                                    this.do_delete_episode(&key, cx);
                                } else {
                                    this.do_delete_segment(&key, cx);
                                }

                                cx.notify();
                            })),
                    ),
            );

        Some(modal_layer(window, Some(p.overlay_image), close, dialog).into_any_element())
    }

    fn notice(&self, window: &Window, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, text) = self.store.read(cx).storyboard.notice.clone()?;
        let size = window.viewport_size();

        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).position_mode(AnchoredPositionMode::Window).child(
                    div().w(size.width).h(size.height).flex().items_end().justify_center().pb(px(16.)).child(
                        div()
                            .min_h(px(40.))
                            .max_w(px(f32::from(size.width) - 32.))
                            .px(px(16.))
                            .py(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(12.))
                            .bg(p.surface)
                            .shadow(p.popover())
                            .t_body()
                            .text_color(p.primary)
                            .child(text),
                    ),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

impl Render for StoryboardStage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();

        // 聊天里定位到段落：切到它所在的集并选中它，随后滚到它的详情块并高亮
        let request = self.store.update(cx, |store, _| store.storyboard.focus.take());

        if let Some((key, _)) = request {
            let episode = self
                .store
                .read(cx)
                .board
                .as_ref()
                .and_then(|board| board.shots.iter().find(|shot| shot.key == key))
                .map(|shot| shot.episode.clone());

            if let Some(episode) = episode {
                self.selected = Some(episode);
                self.flash = Some((key.clone(), Instant::now()));
                self.jump(key, true, cx);
            }
        }

        let (dark, ink) = (p.dark, p.primary);
        self.store.update(cx, |store, cx| store.ensure_model_icons(dark, ink, cx));

        let (episodes, current, shots, loaded) = {
            let store = self.store.read(cx);

            match store.board.as_ref() {
                Some(board) => {
                    let mut episodes = board.episodes.clone();
                    episodes.sort_by_key(|episode| episode.number);

                    let current = self.current_episode(&episodes);
                    let mut shots: Vec<shotpoet_core::agent::Shot> =
                        board.shots.iter().filter(|shot| shot.episode == current).cloned().collect();

                    shots.sort_by_key(|shot| shot.number);

                    (episodes, current, shots, true)
                }
                None => (Vec::new(), String::new(), Vec::new(), false),
            }
        };

        if !cx.has_active_drag() {
            self.drag = None;
        }

        let jump_to = self.jump.as_ref().map(|jump| jump.key.clone());

        if let Some(key) = &jump_to
            && let Some(index) = shots.iter().position(|shot| &shot.key == key)
        {
            self.picks.insert(current.clone(), key.clone());
            self.advance_jump(index, window);
        } else {
            self.jump = None;
            if self.last_scroll.as_ref().is_none_or(|(episode, y)| episode != &current || *y != self.scroll.offset().y) {
                self.follow_scroll(&current, &shots);
            }
        }
        self.last_scroll = Some((current.clone(), self.scroll.offset().y));

        let picked = self
            .picks
            .get(&current)
            .filter(|key| shots.iter().any(|shot| &shot.key == *key))
            .cloned()
            .or_else(|| shots.first().map(|shot| shot.key.clone()))
            .unwrap_or_default();

        // 各段落的详情块：已删除的段落的块随之丢弃
        {
            let store = self.store.read(cx);
            let board = store.board.as_ref();

            self.blocks.retain(|key, _| board.is_some_and(|board| board.shots.iter().any(|shot| &shot.key == key)));
        }

        let wide = f32::from(self.body.size().width) - 32. >= 760.;
        let host = cx.entity().downgrade();
        // 只给可见范围及其前后各一屏的段落建块，其余用等高的占位；块高按最近一次渲染的实际高度，没渲染过的按估算值
        let estimate = if wide { 36. + 382. + 4. } else { 36. + 230. + 4. + 382. + 4. };
        let head = 16. + 64. + Self::STRIP_HEIGHT;
        let scrolled = (-f32::from(self.scroll.offset().y)).max(0.);
        let viewport = f32::from(self.scroll.bounds().size.height).max(700.);
        let heights = self.heights.borrow().clone();
        let height_of = |key: &str| heights.get(key).copied().unwrap_or(estimate) + 16.;
        let mut first = 0;
        let mut last = 0;
        let mut top = head;

        for (position, shot) in shots.iter().enumerate() {
            let bottom = top + height_of(&shot.key);

            if bottom < scrolled - viewport {
                first = position + 1;
            }

            if top <= scrolled + viewport * 2. {
                last = position + 1;
            }

            top = bottom;
        }

        for (position, shot) in shots.iter().enumerate() {
            let wanted = (position >= first && position < last) || jump_to.as_deref() == Some(shot.key.as_str());

            if !wanted {
                continue;
            }

            let focus = self.focus.as_deref() == Some(shot.key.as_str());
            let block = self.blocks.entry(shot.key.clone()).or_insert_with(|| {
                let key = shot.key.clone();
                let store = self.store.clone();
                let host = host.clone();
                let heights = self.heights.clone();

                cx.new(|cx| SegmentBlock::new(key, store, host, heights, window, cx))
            });

            let flash =
                self.flash.as_ref().filter(|(key, at)| *key == shot.key && at.elapsed() < Duration::from_millis(600)).map(|(_, at)| *at);

            block.update(cx, |block, cx| block.set_layout(wide, focus, flash, window, cx));
        }

        if self.focus.as_ref().is_some_and(|key| self.blocks.contains_key(key)) {
            self.focus = None;
        }

        // 弹窗、菜单与拖动排序由故事板响应 `Esc`
        if (self.confirm.is_some() || self.menu.is_some() || self.drag.is_some()) && !self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }

        let header = self.render_header(&episodes, cx);
        let strips = self.render_strips(&episodes, &shots, &current, &picked, window, cx);
        let confirm = self.confirm_dialog(window, p, cx);
        let notice = self.notice(window, p, cx);
        let entity = cx.entity_id();
        let strip_top = self.strip_top(&episodes, !shots.is_empty() || !episodes.is_empty());

        let content = if !loaded {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .t_body()
                .text_color(p.tertiary)
                .child(t("common.loading"))
                .into_any_element()
        } else if episodes.is_empty() {
            self.render_empty(cx)
        } else {
            let blocks: Vec<AnyElement> = shots
                .iter()
                .enumerate()
                .map(|(position, shot)| {
                    match self
                        .blocks
                        .get(&shot.key)
                        .filter(|_| (position >= first && position < last) || jump_to.as_deref() == Some(shot.key.as_str()))
                    {
                        Some(block) => block.clone().into_any_element(),
                        None => div().h(px(height_of(&shot.key) - 16.)).into_any_element(),
                    }
                })
                .collect();

            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("storyboard-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .on_scroll(cx.listener(|this, _, _, cx| {
                            this.jump = None;
                            cx.notify();
                        }))
                        .v_flex()
                        .px(px(16.))
                        .pt(px(16.))
                        .pb(px(16.))
                        .gap(px(0.))
                        .child(strips.episodes)
                        .child(div().h(px(Self::STRIP_HEIGHT)).flex_none())
                        .when(shots.is_empty(), |el| {
                            el.child(
                                div()
                                    .py(px(24.))
                                    .flex()
                                    .justify_center()
                                    .t_body()
                                    .text_color(p.tertiary)
                                    .child(t("agent.storyboard.noSegments")),
                            )
                        })
                        .children(blocks.into_iter().map(|block| div().flex_none().pb(px(16.)).child(block))),
                )
                .child(div().absolute().left_0().right_0().top(strip_top).child(strips.segments))
                .into_any_element()
        };

        let mut shell = crate::workspace::card::CardShell::new(super::Stage::Storyboard, t("agent.storyboard.title"))
            .actions(header.actions)
            .scroll(false);
        if let Some(extra) = header.sync {
            shell = shell.title_extra(extra);
        }
        let body = div()
            .v_flex()
            .size_full()
            .children(header.settings_row)
            .child(div().relative().flex_1().min_h_0().child(self.body.element(entity)).child(content));
        let card = div().id("storyboard-card").size_full().text_color(p.primary).child(shell.body(body));

        div()
            .id("storyboard-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }

                if this.drag.take().is_some() {
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                    cx.notify();
                } else if this.confirm.take().is_some() {
                    cx.notify();
                } else if this.menu.is_some() {
                    this.close_menu(cx);
                }
            }))
            .size_full()
            .child(card)
            .children(confirm)
            .children(notice)
    }
}

pub(super) struct Strips {
    pub episodes: AnyElement,
    pub segments: AnyElement,
}
