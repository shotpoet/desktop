//! 段落详情块的标题栏、提示词与视频面板

use std::time::Instant;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::ShotContentPatch;

use super::StoryboardStage;
use super::kit::{Tip, dropdown, popup_box};
use super::logic::*;
use super::player::ShotPlayer;
use super::prompt::PromptState;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, OpenCanvas};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

/// 各详情块最近一次的高度，宿主据此给没渲染的段落留出等高的占位
pub type Heights = std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, f32>>>;

/// 详情块里的下拉与弹层
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockMenu {
    Ask,
    Versions,
    More,
    Model,
    Params,
    Reference,
    LayoutVersions,
}

pub struct SegmentBlock {
    pub(super) key: String,
    pub(super) store: Entity<AppStore>,
    pub(super) host: WeakEntity<StoryboardStage>,
    pub(super) wide: bool,
    pub(super) menu: Option<BlockMenu>,
    pub(super) closed: Option<(BlockMenu, Instant)>,
    name_input: Option<Entity<InputState>>,
    name_cancelled: bool,
    ask_input: Entity<TextareaState>,
    canvas_target: Option<OpenCanvas>,
    pub(super) prompt: PromptState,
    pub(super) player: Option<(String, Entity<ShotPlayer>)>,
    pub(super) picking: bool,
    pub(super) layout_preview: Option<String>,
    flash: Option<Instant>,
    focus_handle: FocusHandle,
    /// 视频文件有没有音轨，按地址缓存
    pub(super) audio: std::collections::HashMap<String, bool>,
    pub(super) probing: std::collections::HashSet<String>,
    pub(super) video_measure: super::fit::Measure,
    heights: Heights,
}

impl SegmentBlock {
    pub fn new(
        key: String,
        store: Entity<AppStore>,
        host: WeakEntity<StoryboardStage>,
        heights: Heights,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let ask_input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.workspace.askPlaceholder")));
        let prompt = PromptState::new(&key, &store, window, cx);

        Self {
            key,
            store,
            host,
            wide: false,
            menu: None,
            closed: None,
            name_input: None,
            name_cancelled: false,
            ask_input,
            canvas_target: None,
            prompt,
            player: None,
            picking: false,
            layout_preview: None,
            flash: None,
            focus_handle: cx.focus_handle(),
            audio: Default::default(),
            probing: Default::default(),
            video_measure: Default::default(),
            heights,
        }
    }

    /// 宿主给出的布局：块宽不足 760 时两个面板上下排列；新加的段落挂上后聚焦它的提示词
    pub fn set_layout(&mut self, wide: bool, focus: bool, flash: Option<Instant>, window: &mut Window, cx: &mut Context<Self>) {
        self.wide = wide;
        self.flash = flash;

        if flash.is_some() {
            // 高亮 600ms 内持续重绘
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }

        if focus {
            self.prompt.focus_end(window, cx);
        }
    }

    pub(super) fn shot(&self, cx: &App) -> Option<shotpoet_core::agent::Shot> {
        self.store.read(cx).board.as_ref()?.shots.iter().find(|shot| shot.key == self.key).cloned()
    }

    /// 提示词和视频等宽，视频画面两侧各有 16 的留白
    pub(super) fn panel_width(&self) -> f32 {
        f32::from(self.video_measure.size().width) + 32.
    }

    pub(super) fn toggle_menu(&mut self, menu: BlockMenu, cx: &mut Context<Self>) {
        if self.menu == Some(menu) {
            self.menu = None;
        } else if self.closed.is_some_and(|(id, at)| id == menu && at.elapsed().as_millis() < 250) {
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

    pub(super) fn action(
        &self,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();

        move |_, cx| {
            let _ = this.update(cx, |this, cx| f(this, cx));
        }
    }

    fn start_name_edit(&mut self, shot_name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));

        input.update(cx, |state, cx| {
            state.set_value(shot_name, window, cx);
            state.focus(window, cx);
        });

        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.finish_name(input.clone(), false, window, cx),
            InputEvent::Blur => this.finish_name(input.clone(), false, window, cx),
            _ => {}
        })
        .detach();

        self.name_cancelled = false;
        self.name_input = Some(input);
        cx.notify();
    }

    /// 保存名称：去掉首尾空白，可清空，没有变化时不保存
    fn finish_name(&mut self, input: Entity<InputState>, cancel: bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.name_input.is_none() {
            return;
        }

        self.name_input = None;
        cx.notify();

        if cancel || self.name_cancelled {
            return;
        }

        let name: String = input.read(cx).value().trim().chars().take(MAX_SHOT_NAME).collect();
        let Some(shot) = self.shot(cx) else { return };

        if name != shot.name {
            let key = self.key.clone();
            let failure = t("agent.storyboard.saveFailed");

            self.store.update(cx, |store, cx| {
                store.save_shot(&key, ShotContentPatch { name: Some(name), ..Default::default() }, failure, |_, _, _| {}, cx)
            });
        }
    }

    fn name_field(&mut self, shot: &shotpoet_core::agent::Shot, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match self.name_input.clone() {
            None => {
                let name = shot.name.clone();

                div()
                    .id("segment-name")
                    .h(px(24.))
                    .min_w_0()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .t_body_strong()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.primary)
                    .cursor_pointer()
                    .hover(|el| el.bg(p.alpha1))
                    .tip(shot_label(shot), p)
                    .child(div().min_w_0().truncate().child(shot_label(shot)))
                    .on_click(cx.listener(move |this, _, window, cx| this.start_name_edit(name.clone(), window, cx)))
                    .into_any_element()
            }
            Some(input) => div()
                .h(px(24.))
                .min_w_0()
                .px(px(6.))
                .h_flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(6.))
                .bg(p.surface_hover)
                .t_body_strong()
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().flex_none().child(shot_number(shot.number)))
                .child(div().w(px(160.)).min_w_0().child(Input::new(&input).appearance(false).bordered(false).focus_bordered(false)))
                .on_key_down(cx.listener({
                    let input = input.clone();

                    move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            this.name_cancelled = true;
                            this.finish_name(input.clone(), true, window, cx);
                        }
                    }
                }))
                .into_any_element(),
        }
    }

    fn send_to_canvas(&self, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let saved = move |shot: &shotpoet_core::agent::Shot, cx: &App| {
            let Some(host) = host.upgrade() else { return false };
            let Some(block) = host.read(cx).blocks.get(&shot.key) else { return true };
            let block = block.read(cx);
            let prompt = if block.prompt.dialog_editing { &block.prompt.dialog } else { &block.prompt.editor };
            block.name_input.as_ref().is_none_or(|input| input.read(cx).value().trim() == shot.name)
                && super::prompt::serialize_prompt(&prompt.read(cx).content()) == shot.prompt
        };
        let block = cx.entity().downgrade();
        let linked = move |target, cx: &mut App| {
            let _ = block.update(cx, |block, cx| {
                block.canvas_target = Some(target);
                cx.notify();
            });
        };

        self.store.update(cx, |store, cx| store.send_to_canvas(&self.key, saved, linked, cx));
    }

    fn canvas_actions(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = self.store.read(cx);
        let compact = !self.wide && self.panel_width() < 400.;
        let shots = state.selection.shots(&self.key);
        let sending = shots.iter().any(|key| state.storyboard.sending_to_canvas.contains(key));
        let label = if shots.len() > 1 {
            t_with("agentSelection.send", &[("count", shots.len().to_string())])
        } else {
            t("agent.storyboard.sendToCanvas")
        };

        div()
            .h_flex()
            .flex_none()
            .items_center()
            .when_some(self.canvas_target.clone(), |row, target| {
                row.child(
                    div()
                        .id("open-canvas")
                        .h(px(24.))
                        .rounded(px(8.))
                        .h_flex()
                        .items_center()
                        .t_caption()
                        .text_color(p.accent)
                        .cursor_pointer()
                        .hover(|el| el.bg(p.alpha1))
                        .tip(t("agent.storyboard.openCanvas"), p)
                        .when(compact, |el| el.w(px(24.)).justify_center().child(icon("arrow-right", 16, p.accent)))
                        .when(!compact, |el| el.px(px(8.)).child(t("agent.storyboard.openCanvas")))
                        .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(target.clone())))),
                )
            })
            .child(
                div()
                    .id("send-to-canvas")
                    .h(px(24.))
                    .min_w(px(24.))
                    .h_flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .tip(label, p)
                    .child(icon("nav-canvas", 16, p.secondary))
                    .when(shots.len() > 1 && !compact, |el| {
                        el.gap(px(3.)).px(px(6.)).t_caption().text_color(p.accent).child(shots.len().to_string())
                    })
                    .when(sending, |el| el.opacity(0.6))
                    .when(!sending, |el| {
                        el.cursor_pointer().hover(|el| el.bg(p.alpha1)).on_click(cx.listener(|this, _, _, cx| this.send_to_canvas(cx)))
                    }),
            )
            .into_any_element()
    }

    fn ask_popover(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = self.key.clone();
        let input = self.ask_input.clone();
        let close = self.action(cx, |this, cx| this.close_menu(cx));

        div()
            .relative()
            .flex_none()
            .child(
                div()
                    .id("ask-agent")
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(self.menu == Some(BlockMenu::Ask), |el| el.bg(p.alpha1))
                    .hover(|el| el.bg(p.alpha1))
                    .when(self.menu != Some(BlockMenu::Ask), |el| el.tip(t("agent.workspace.askAgent"), p))
                    .child(icon("nav-agent", 16, p.secondary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_menu(BlockMenu::Ask, cx);
                        this.ask_input.update(cx, |state, cx| state.focus(window, cx));
                    })),
            )
            .when(self.menu == Some(BlockMenu::Ask), |el| {
                el.child(dropdown(
                    false,
                    true,
                    24.,
                    close,
                    popup_box(p).w(px(360.)).p(px(12.)).gap(px(8.)).child(Textarea::new(&input).h(px(72.))).child(
                        div().h_flex().justify_end().child(
                            div()
                                .id("ask-send")
                                .w(px(32.))
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(10.))
                                .bg(p.primary)
                                .cursor_pointer()
                                .hover(|el| el.opacity(0.88))
                                .child(icon("arrow-up", 16, p.inverse))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let text = this.ask_input.read(cx).value().to_string();

                                    this.ask_input.update(cx, |state, cx| state.set_value("", window, cx));
                                    this.close_menu(cx);
                                    this.store.update(cx, |store, cx| store.ask_agent_about_shot(&key, text, cx));
                                })),
                        ),
                    ),
                ))
            })
            .into_any_element()
    }

    /// 开关详情块里的删除：交给宿主弹出确认框
    fn ask_delete(&mut self, cx: &mut Context<Self>) {
        let key = self.key.clone();

        let _ = self.host.update(cx, |host, cx| host.ask_delete_segment(&key, cx));
    }
}

impl Render for SegmentBlock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let Some(shot) = self.shot(cx) else { return div().into_any_element() };
        // 菜单、资源库面板或放大编辑打开时焦点放进详情块，Esc 才能关闭它们（编辑提示词时 Esc 由编辑器自己处理）
        let overlay = self.menu.is_some() || self.picking || self.prompt.enlarged;

        if self.layout_preview.is_some() && !self.focus_handle.is_focused(window)
            || overlay && !self.prompt.dialog_editing && !self.focus_handle.contains_focused(window, cx)
        {
            window.focus(&self.focus_handle, cx);
        }

        let name = self.name_field(&shot, p, cx);
        let canvas_actions = self.canvas_actions(p, cx);
        let ask = self.ask_popover(p, cx);
        let prompt_panel = self.render_prompt(&shot, window, cx);
        let video_panel = self.render_video(&shot, window, cx);
        let enlarged = self.render_enlarged(&shot, window, cx);
        let preview = self.layout_viewer(&shot, window, cx);
        let mention = format!("shot:{}", self.key);
        let selected = self.store.read(cx).selection.contains(&mention);

        div()
            .id("segment-block")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" || (this.prompt.mention.is_some() && this.layout_preview.is_none()) {
                    return;
                }

                if this.layout_preview.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                } else if this.menu.is_some() {
                    this.close_menu(cx);
                } else if this.picking {
                    this.picking = false;
                    cx.notify();
                } else if this.prompt.enlarged {
                    if this.prompt.dialog_editing {
                        window.blur(cx);
                        this.close_enlarged(cx);
                    } else {
                        this.close_enlarged(cx);
                    }
                }
            }))
            .v_flex()
            .relative()
            .w_full()
            .rounded(px(18.))
            .bg(p.background)
            .when(selected, |el| el.shadow(crate::stages::selection_ring(p)))
            .when(shot.status == "skipped", |el| el.opacity(0.6))
            .child(
                div()
                    .h(px(36.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .pr(px(12.))
                    .pl(px(14.))
                    .child(crate::stages::pick(self.store.clone(), mention, selected, p))
                    .child(name)
                    .child(div().ml(px(8.)).px(px(6.)).flex_none().t_caption().text_color(p.tertiary).child(duration_label(shot.seconds)))
                    .child(div().min_w(px(8.)).flex_1())
                    .child(canvas_actions)
                    .child(ask)
                    .child(
                        div()
                            .id("delete-segment")
                            .w(px(24.))
                            .h(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|el| el.bg(p.alpha1))
                            .tip(t("agent.storyboard.deleteSegment"), p)
                            .child(icon("close", 16, p.secondary))
                            .on_click(cx.listener(|this, _, _, cx| this.ask_delete(cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .gap(px(4.))
                    .px(px(4.))
                    .pb(px(4.))
                    .when(self.wide, |el| el.flex_row())
                    .when(!self.wide, |el| el.flex_col())
                    .child(prompt_panel)
                    .child(div().absolute().top_0().bottom_0().left_0().right_0().flex().items_center().justify_center().child(
                        div().w(px(32.)).h(px(32.)).flex().items_center().justify_center().rounded(px(10.)).bg(p.background).child(
                            if self.wide {
                                icon("arrow-right", 20, p.tertiary)
                            } else {
                                icon("arrow-right", 20, p.tertiary).with_transformation(Transformation::rotate(percentage(0.25)))
                            },
                        ),
                    ))
                    .child(video_panel),
            )
            .children(enlarged)
            .children(preview)
            .child({
                let heights = self.heights.clone();
                let key = self.key.clone();

                canvas(
                    move |bounds, _, _| {
                        heights.borrow_mut().insert(key.clone(), f32::from(bounds.size.height));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            })
            .when_some(self.flash, |el, at| {
                let fade = 1.0 - (at.elapsed().as_secs_f32() / 0.6).min(1.0);

                el.child(div().absolute().inset_0().rounded(px(18.)).shadow(vec![BoxShadow {
                    color: Rgba { a: fade, ..p.accent }.into(),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(2.),
                    inset: true,
                }]))
            })
            .into_any_element()
    }
}
