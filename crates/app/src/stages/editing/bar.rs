//! 顶栏（集、方案、成片版本、分享与导出）与弹层（菜单、确认框、提示）

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::Edit;

use super::widgets::{Tip as _, drop_button, inset_ring, pill};
use super::{Choice, CutView, Dialog, EditingStage, Menu, PickCallback};
use crate::i18n::{Language, language, t, t_with};
use crate::store::editing::edit_id;
use crate::theme::{Palette, Typography};
use crate::ui::icon;
use crate::ui::motion::cubic_out;

fn episode_tag(number: i64) -> String {
    format!("EP {number:02}")
}

fn cut_time(timestamp: i64) -> Option<String> {
    let time = chrono::DateTime::from_timestamp_millis(timestamp)?.with_timezone(&chrono::Local);
    let format = if language() == Language::Es { "%-d/%-m %H:%M" } else { "%-m/%-d %H:%M" };
    Some(time.format(format).to_string())
}

/// 操作菜单里的一行
#[derive(Clone)]
pub struct Action {
    pub icon: &'static str,
    pub label: String,
    pub enabled: bool,
    /// 单选项的选中状态
    pub checked: Option<bool>,
    /// 与上一行之间画分隔线
    pub apart: bool,
    pub on_pick: Rc<dyn Fn(&mut EditingStage, &mut Window, &mut Context<EditingStage>)>,
}

impl Action {
    pub fn new(
        icon: &'static str,
        label: String,
        on_pick: impl Fn(&mut EditingStage, &mut Window, &mut Context<EditingStage>) + 'static,
    ) -> Self {
        Self { icon, label, enabled: true, checked: None, apart: false, on_pick: Rc::new(on_pick) }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn apart(mut self) -> Self {
        self.apart = true;
        self
    }
}

/// 菜单里的一行：高 36、圆角 12，选中项 `surface-hover` 底
pub fn menu_row(id: impl Into<ElementId>, selected: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .h(px(36.))
        .items_center()
        .gap_2()
        .px_2()
        .rounded(px(12.))
        .t_body()
        .text_color(p.primary)
        .cursor_pointer()
        .when(selected, |row| row.bg(p.surface_hover))
        .hover(move |style| style.bg(p.surface_hover))
}

fn menu_separator(p: Palette) -> Div {
    div().mx_2().my_2().h(px(1.)).bg(p.surface_hover)
}

impl EditingStage {
    /// 顶栏：高 52，集、方案、成片版本、分享与导出
    pub(super) fn render_bar(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let board = store.board.clone();
        let scope = store.editing_scope();
        let edits = store.scope_edits();
        let current = store.current_edit();
        let (timeline, layout) = self.snapshot(cx);
        let Some(board) = board else { return div().into_any_element() };

        let narrow = self.bounds_of("body").is_some_and(|bounds| f32::from(bounds.size.width) < 768.);
        let compact = narrow && cx.global::<crate::editors::Settings>().tool != crate::editors::Tool::ShotPoet;
        let episode = board.episodes.iter().find(|episode| episode.key == scope);
        let scope_label = match episode {
            Some(episode) if compact => episode_tag(episode.number),
            Some(episode) => format!(
                "{}{}",
                episode_tag(episode.number),
                if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) }
            ),
            None => t("agent.editing.collection"),
        };
        let open = |menu: &Option<Menu>, which: fn(&Menu) -> bool| menu.as_ref().is_some_and(which);
        let menu = self.menu.clone();

        let scope_pill = pill("scope-pill", open(&menu, |menu| matches!(menu, Menu::Scope)), p)
            .when(compact, |d| d.px_2().gap_1())
            .tip(t("agent.editing.episodes"))
            .child(div().min_w_0().truncate().child(scope_label))
            .child(icon("chevron-down", 16, p.secondary))
            .child(self.measure("pill:scope"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = Some(Menu::Scope);
                cx.notify();
            }));

        let collection = scope.is_empty();
        let cuts_pill = (!(collection && edits.is_empty())).then(|| {
            pill("cuts-pill", open(&menu, |menu| matches!(menu, Menu::Cuts(_))), p)
                .when(compact, |d| d.px_2().gap_1())
                .when(!compact, |d| d.child(icon("layers", 16, p.secondary)))
                .child(div().min_w_0().truncate().child(current.as_ref().map_or_else(|| t("agent.editing.cuts"), |edit| edit.name.clone())))
                .child(icon("chevron-down", 16, p.secondary))
                .child(self.measure("pill:cuts"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_cuts("pill:cuts", cx);
                }))
        });

        let share_enabled = current.as_ref().is_some_and(|edit| !super::VersionMenu::versions(store, &edit.key, &edit.episode).is_empty());
        let show_versions = !compact || share_enabled;
        let version_pill = (current.is_some() && show_versions).then(|| self.version_menu.clone());
        let export_enabled = current.is_some() && layout.duration > 0.0;

        let share = div()
            .id("share")
            .h_flex()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .gap_2()
            .items_center()
            .rounded(px(8.))
            .bg(p.surface)
            .t_body_strong()
            .shadow(vec![inset_ring(p.border)])
            .text_color(if share_enabled { p.primary } else { p.disabled })
            .when(share_enabled, |button| button.cursor_pointer().hover(move |style| style.bg(p.surface_hover)))
            .child(icon("share", 20, if share_enabled { p.primary } else { p.disabled }))
            .when(!narrow, |button| button.child(t("agent.editing.share")))
            .when(narrow, |button| button.px(px(6.)))
            .when(share_enabled, |button| {
                button.on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.editing.share_requests += 1;
                        cx.notify();
                    });
                }))
            });

        let canvas = store.canvas_board.is_some();
        let export = self.export_button(export_enabled, narrow, p, cx).into_any_element();
        let export =
            self.editor_actions(export, current.is_some() && timeline.tracks.iter().any(|track| !track.items.is_empty()), narrow, p, cx);
        let export = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_none()
            .when(current.is_some(), |buttons| {
                buttons.child(
                    div()
                        .id("open-studio")
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .h(px(32.))
                        .px_2()
                        .rounded(px(8.))
                        .bg(p.surface)
                        .shadow(vec![inset_ring(p.border)])
                        .text_color(p.primary)
                        .t_body_strong()
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.surface_hover))
                        .tip(t("studio.title"))
                        .child(icon("agent-editing", 18, p.primary))
                        .when(!narrow, |d| d.child(t("studio.title")))
                        .on_click(cx.listener(|this, _, window, cx| crate::studio::open(this.store.clone(), window, cx))),
                )
            })
            .child(export)
            .into_any_element();
        if self.cut_view == CutView::Full {
            return self.studio_bar(export_enabled, p, cx);
        }
        if canvas {
            return self.cut_bar(cuts_pill.map(IntoElement::into_any_element), export, p, cx);
        }
        div()
            .h_flex()
            .h(px(52.))
            .flex_none()
            .px_4()
            .gap_2()
            .items_center()
            .child(scope_pill)
            .children(cuts_pill)
            .children(version_pill)
            .child(div().flex_1().min_w_0())
            .when(show_versions, |bar| bar.child(share))
            .child(export)
            .into_any_element()
    }

    /// 在 `anchor` 下方打开方案菜单
    pub(super) fn open_cuts(&mut self, anchor: &'static str, cx: &mut Context<Self>) {
        self.menu = Some(Menu::Cuts(anchor));
        self.renaming = None;
        self.store.update(cx, |store, cx| {
            if store.canvas_board.is_some() && store.account.workspace.is_some() && !store.editing.playing {
                store.refresh_canvas_cuts(cx);
            }
        });
        cx.notify();
    }

    /// 在 `anchor` 下方打开一组操作
    pub(super) fn open_actions(&mut self, anchor: &str, width: f32, rows: Vec<Action>, cx: &mut Context<Self>) {
        self.menu = Some(Menu::Actions { anchor: anchor.to_owned(), width, rows: Rc::new(rows) });
        cx.notify();
    }

    /// 导出按钮：高 32、圆角 8，`surface` 底加描边
    fn export_button(&self, enabled: bool, narrow: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("export")
            .h_flex()
            .h(px(32.))
            .px(px(8.))
            .gap(px(6.))
            .flex_none()
            .items_center()
            .rounded(px(8.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .t_body_strong()
            .text_color(if p.dark { p.on_image } else { p.primary })
            .whitespace_nowrap()
            .child(icon("export-line", 20, if p.dark { p.on_image } else { p.primary }))
            .when(!narrow, |button| button.pr(px(10.)).child(t("agent.editing.confirmExport")))
            .when(!enabled, |button| button.opacity(0.48))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover))
                    .active(move |style| style.bg(p.surface_pressed))
                    .on_click(cx.listener(|this, _, _, cx| this.request_export(cx)))
            })
    }

    fn request_export(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            if store.canvas_board.is_some() {
                store.ensure_canvas_edit(
                    |store, _, cx| {
                        store.editing.export_requests += 1;
                        cx.notify();
                    },
                    cx,
                );
                return;
            }
            store.flush_all(cx);
            store.editing.export_requests += 1;
            cx.notify();
        });
    }

    /// 浮层的顶栏：高 64，左侧返回，标题居中，右侧导出、智能工具与更多操作
    fn studio_bar(&mut self, export_enabled: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let local = store.local_cuts();
        let timeline = store.current_timeline();
        let updates = store.replacements(&timeline).len();
        let name = store.current_edit_ref().map(|edit| edit.name.clone()).unwrap_or_default();
        let status = self.cut_status(&timeline, p, cx);
        let corner = |id: &'static str, glyph: &'static str, label: String| {
            div()
                .id(id)
                .relative()
                .size(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .cursor_pointer()
                .hover(move |style| style.bg(p.surface_hover))
                .child(icon(glyph, 24, p.primary))
                .tip(label)
        };

        let bar = div()
            .relative()
            .h_flex()
            .h(px(64.))
            .flex_none()
            .px(px(12.))
            .items_center()
            .window_control_area(WindowControlArea::Drag)
            .child(crate::workspace::chrome::traffic_lights().when(!cfg!(target_os = "macos") || self.fullscreen, |gap| gap.w_0()))
            .child(
                div()
                    .id("cut-back")
                    .size(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover))
                    .active(move |style| style.bg(p.surface_pressed))
                    .child(icon("arrow-back", 24, p.primary))
                    .tip(t("desktop.cut.back"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CutView::Closed))),
            )
            .child(
                div()
                    .absolute()
                    .left(px(260.))
                    .right(px(260.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .t_title()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.primary)
                    .child(div().min_w_0().truncate().child(t_with("desktop.cut.heading", &[("name", name)]))),
            )
            .child(div().flex_1())
            .when(updates > 0, |bar| {
                bar.child(
                    pill("cut-updates", matches!(self.menu, Some(Menu::Updates)), p)
                        .relative()
                        .mr(px(8.))
                        .child(icon("sync", 16, p.accent))
                        .child(div().truncate().child(t_with("canvas.cut.updates", &[("count", updates.to_string())])))
                        .child(self.measure("pill:updates"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = Some(Menu::Updates);
                            cx.notify();
                        })),
                )
            })
            .child(self.export_button(export_enabled, false, p, cx))
            .child(div().ml(px(27.)).mr(px(16.)).h(px(16.)).w(px(1.)).flex_none().bg(p.border_strong))
            .when(!local, |bar| {
                bar.child(
                    corner("cut-tools", "robot", t("desktop.cut.tools"))
                        .mr(px(4.))
                        .child(self.measure("cut-tools"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_tools(cx))),
                )
            })
            .child(
                corner("cut-setup", "nut", t("desktop.cut.setup"))
                    .child(self.measure("cut-setup"))
                    .on_click(cx.listener(|this, _, _, cx| this.open_setup(cx))),
            )
            .child(crate::workspace::chrome::window_controls());

        div().v_flex().flex_none().child(bar).children(status).into_any_element()
    }

    /// 智能工具：粗剪、对比粗剪、擦除字幕与识别语音
    fn open_tools(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let rough = !store.editing.roughing && store.rough_footage().0 > 0;
        let erase = self.erasable(cx);
        let speech = store.editing.quote.as_ref().is_some_and(|quote| quote.available)
            && !store.editing.transcribing
            && self.snapshot(cx).1.duration > 0.0;
        let mut rows = vec![
            Action::new(
                "enhance",
                t(if store.editing.roughing { "canvas.cut.roughBusy" } else { "canvas.cut.rough" }),
                |this, window, cx| {
                    this.open_rough(window, cx);
                },
            )
            .enabled(rough),
        ];

        if store.rough_comparison().is_some() {
            rows.push(Action::new("replace", t("canvas.cut.changes.title"), |this, _, cx| {
                this.menu = Some(Menu::Compare);
                cx.notify();
            }));
        }

        rows.push(
            Action::new("erase-subtitles", t("common.eraseSubtitles"), |this, _, cx| {
                if let Some(key) = this.erasable(cx) {
                    this.open_erase(key, cx);
                }
            })
            .enabled(erase.is_some()),
        );
        rows.push(Action::new("voice", t("agent.editing.transcribe"), |this, _, cx| this.ask_transcribe(cx)).enabled(speech));
        self.open_actions("cut-tools", 240., rows, cx);
    }

    /// 更多操作：专业剪辑、发送到所选的剪辑工具、显示剪辑节点与停靠到画布
    fn open_setup(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let local = store.local_cuts();
        let ready = store.editing.cuts_ready;
        let clips = store.current_timeline().tracks.iter().any(|track| !track.items.is_empty());
        let tool = cx.global::<crate::editors::Settings>().tool;
        let mut rows = vec![Action::new("agent-editing", t("studio.title"), |this, window, cx| {
            crate::studio::open(this.store.clone(), window, cx);
        })];

        if tool != crate::editors::Tool::ShotPoet {
            rows.push(Action::new("share", tool.action(), |this, _, cx| this.request_editor(None, cx)).enabled(clips));
        }

        if ready && !local {
            rows.push(
                Action::new("nav-canvas", t("canvas.cut.showNode"), |this, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.ensure_canvas_edit(|_, edit, cx| cx.emit(crate::store::ShowCut(edit.key)), cx);
                    });
                })
                .apart(),
            );
        }

        rows.push(Action::new("dock-bottom", t("desktop.cut.dock"), |this, window, cx| {
            this.focus.focus(window, cx);
            cx.emit(CutView::Dock);
        }));
        self.open_actions("cut-setup", 220., rows, cx);
    }

    pub(super) fn finish_rename(&mut self, event: Option<&InputEvent>, cx: &mut Context<Self>) {
        let Some(target) = self.renaming.take() else { return };
        if event.is_some() || target.restored {
            let explicit = matches!(event, Some(InputEvent::PressEnter { .. }));
            let name = self.name_input.read(cx).value().trim().to_owned();
            self.store.update(cx, |store, cx| {
                let Some(edit) = store.scope_edits().into_iter().find(|edit| store.cut_matches(edit, &target.id)) else {
                    store.notify_editing(t("canvasCuts.review"), false, cx);
                    return;
                };
                let id = edit_id(&edit);
                store.editing.cut_name_drafts.remove(&id);
                if name.is_empty() || name == target.original || name == edit.name {
                    return;
                }
                if edit.name != target.original || (target.restored && !explicit) {
                    store.editing.cut_name_drafts.insert(id, name);
                    if edit.name != target.original {
                        store.notify_editing(t("canvas.history.renameConflict"), false, cx);
                    }
                    return;
                }
                store.rename_cut(edit, name, cx);
            });
        }

        self.menu = None;
        cx.notify();
    }

    /// 弹出的菜单：锚在触发按钮下方，点击遮罩关闭
    pub(super) fn render_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.clone()?;
        let compare = matches!(menu, Menu::Compare);
        let color = matches!(menu, Menu::Color(_));
        if compare && self.store.read(cx).rough_comparison().is_none() {
            self.menu = None;
            return None;
        }
        let anchor = match &menu {
            Menu::Scope => "pill:scope".to_owned(),
            Menu::Cuts(anchor) => (*anchor).to_owned(),
            Menu::Updates => "pill:updates".to_owned(),
            Menu::Compare if self.cut_view == CutView::Full => "cut-tools".to_owned(),
            Menu::Compare => "pill:compare".to_owned(),
            Menu::Actions { anchor, .. } => anchor.clone(),
            Menu::Choice(choice) => choice.anchor.clone(),
            Menu::Color(pick) => pick.anchor.clone(),
        };
        let bounds = self.bounds_of(&anchor)?;

        let (width, body) = match menu {
            Menu::Scope => (256., self.scope_menu(p, cx)),
            Menu::Cuts(_) => (320., self.cuts_menu(p, cx)),
            Menu::Updates => (320., self.updates_menu(p, cx)),
            Menu::Compare => (360., self.comparison_menu(p, cx)),
            Menu::Actions { width, rows, .. } => (width, self.actions_menu(&rows, p, cx)),
            Menu::Choice(choice) => (f32::from(bounds.size.width).max(144.), self.choice_menu(choice, p, cx)),
            Menu::Color(pick) => (232., self.color_menu(&pick, p, cx)),
        };
        // 触发元素在窗口右侧时按右边缘对齐
        let left = if bounds.origin.x + px(width) > self.last_size.width - px(24.) {
            bounds.origin.x + bounds.size.width - px(width)
        } else {
            bounds.origin.x
        };
        let position = point(left, bounds.origin.y + bounds.size.height + px(6.));

        let panel = div()
            .id("menu-panel")
            .v_flex()
            .w(px(width))
            .max_h(px(420.))
            .overflow_y_scroll()
            .p_2()
            .when(compare, |panel| {
                panel
                    .w(px(width).min(self.last_size.width - px(32.)))
                    .max_h(px(480.).min(self.last_size.height - px(32.)))
                    .p_3()
                    .gap_3()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.focus.focus(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
            })
            .when(color, |panel| panel.p_3().gap_3())
            .rounded(px(16.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .shadow(p.popover())
            .occlude()
            .children(body)
            .relative()
            .with_animation("menu-open", Animation::new(std::time::Duration::from_millis(220)).with_easing(cubic_out), |panel, t| {
                panel.opacity(t).top(px(-6. * (1. - t)))
            });

        Some(
            deferred(
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.finish_rename(None, cx);
                            this.menu = None;
                            cx.notify();
                        }),
                    )
                    .child(anchored().position(position).snap_to_window_with_margin(px(16.)).child(panel)),
            )
            .with_priority(10)
            .into_any_element(),
        )
    }

    fn scope_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let Some(board) = store.board.as_ref() else { return Vec::new() };
        let current = store.editing_scope();
        let mut episodes: Vec<_> = board.episodes.iter().collect();

        episodes.sort_by_key(|episode| episode.number);

        let mut rows: Vec<AnyElement> = Vec::new();
        let entries: Vec<(String, String)> = episodes
            .into_iter()
            .map(|episode| {
                (
                    episode.key.clone(),
                    format!(
                        "{}{}",
                        episode_tag(episode.number),
                        if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) }
                    ),
                )
            })
            .collect();

        for (key, label) in entries {
            rows.push(self.scope_row(&key, label, key == current && !current.is_empty(), p, cx));
        }

        rows.push(menu_separator(p).into_any_element());
        rows.push(self.scope_row("", t("agent.editing.collection"), current.is_empty(), p, cx));
        rows
    }

    fn scope_row(&self, key: &str, label: String, selected: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = key.to_owned();

        menu_row(SharedString::from(format!("scope-{key}")), selected, p)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(selected, |row| row.child(icon("check", 16, p.primary)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.scroll = point(0., 0.);
                this.store.update(cx, |store, cx| store.set_editing_scope(&key, cx));
            }))
            .into_any_element()
    }

    fn cuts_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let edits = store.scope_edits();
        let current = store.current_edit();
        let mut rows: Vec<AnyElement> = Vec::new();

        for edit in &edits {
            let selected = current.as_ref().is_some_and(|current| edit_id(current) == edit_id(edit));

            if self.renaming.as_ref().is_some_and(|target| store.cut_matches(edit, &target.id)) {
                rows.push(
                    div()
                        .h_flex()
                        .h(px(36.))
                        .w_full()
                        .px_3()
                        .items_center()
                        .rounded(px(12.))
                        .bg(p.surface_hover)
                        .shadow(vec![inset_ring(p.border_strong)])
                        .t_body()
                        .text_color(p.primary)
                        .child(Input::new(&self.name_input).appearance(false).w_full())
                        .into_any_element(),
                );
                continue;
            }

            let id = edit_id(edit);
            let target = id.clone();
            let original = edit.name.clone();
            let rename = div()
                .id(SharedString::from(format!("cut-rename-{id}")))
                .flex_none()
                .flex()
                .size(px(28.))
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .hover(|style| style.bg(p.surface_pressed))
                .tip(t("agent.editing.renameCut"))
                .child(icon("edit", 16, p.secondary))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let draft = this.store.read(cx).editing.cut_name_drafts.get(&target).cloned();
                    this.renaming = Some(super::CutRename { id: target.clone(), original: original.clone(), restored: draft.is_some() });
                    let value = draft.unwrap_or_else(|| original.clone());
                    this.name_input.update(cx, |input, cx| {
                        input.set_value(value, window, cx);
                        input.focus(window, cx);
                    });
                    window.dispatch_action(Box::new(gpui_kit::component::input::SelectAll), cx);
                    cx.notify();
                }));

            rows.push(
                menu_row(SharedString::from(format!("cut-{id}")), selected, p)
                    .child(div().flex_1().min_w_0().truncate().px_1().child(edit.name.clone()))
                    .when(selected, |row| row.child(icon("check", 16, p.primary)))
                    .when_some(edit.created_at.filter(|ms| *ms > 0).and_then(cut_time), |row, time| {
                        row.child(div().flex_none().t_caption().text_color(p.tertiary).child(time))
                    })
                    .child(rename)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        if !selected {
                            this.scroll = point(0., 0.);
                            this.store.update(cx, |store, cx| store.choose_edit(&id, cx));
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        rows.push(menu_separator(p).into_any_element());

        let action = |id: &'static str, name: &'static str, label: String, p: Palette| {
            menu_row(id, false, p).child(icon(name, 16, p.secondary)).child(div().flex_1().min_w_0().truncate().child(label))
        };

        rows.push(
            action("cut-new", "plus", t("agent.editing.newCut"), p)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.store.update(cx, |store, cx| store.create_cut(None, None, cx));
                }))
                .into_any_element(),
        );

        if let Some(edit) = current {
            let duplicate = edit.clone();

            rows.push(
                action("cut-duplicate", "copy", t("agent.editing.duplicateCut"), p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        let name = this.store.read(cx).cut_copy_name(&duplicate);
                        let timeline = duplicate.timeline.clone();
                        this.store.update(cx, |store, cx| store.create_cut(Some(name), Some(timeline), cx));
                    }))
                    .into_any_element(),
            );

            if !edit.key.is_empty() {
                rows.push(
                    action("cut-delete", "delete", t("agent.editing.deleteCut"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.dialog = Some(Dialog::DeleteCut);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }

        rows
    }

    fn actions_menu(&self, rows: &[Action], p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        rows.iter()
            .enumerate()
            .flat_map(|(index, action)| {
                let pick = action.on_pick.clone();
                let color = if action.enabled { p.primary } else { p.disabled };
                let row = div()
                    .id(SharedString::from(format!("action-{index}")))
                    .h_flex()
                    .h(px(36.))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .rounded(px(10.))
                    .t_body()
                    .text_color(color)
                    .child(icon(action.icon, 20, if action.enabled { p.secondary } else { p.disabled }))
                    .child(div().flex_1().min_w_0().truncate().child(action.label.clone()))
                    .when(action.checked == Some(true), |row| row.child(icon("check", 16, p.primary)))
                    .when(action.enabled, |row| {
                        row.cursor_pointer().hover(move |style| style.bg(p.surface_hover)).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.menu = None;
                                pick(this, window, cx);
                                cx.notify();
                            },
                        ))
                    });

                [action.apart.then(|| menu_separator(p).into_any_element()), Some(row.into_any_element())].into_iter().flatten()
            })
            .collect()
    }

    fn choice_menu(&mut self, choice: Choice, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        choice
            .options
            .iter()
            .enumerate()
            .map(|(index, (label, value))| {
                let selected = *value == choice.current;
                let value = value.clone();
                let pick = choice.on_pick.clone();

                menu_row(SharedString::from(format!("choice-{index}")), selected, p)
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .when(selected, |row| row.child(icon("check", 16, p.primary)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        pick(this, &value, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// 下拉选择：选项为 `(显示名, 值)`，选中后调用 `on_pick`
    pub(super) fn select_field(
        &self,
        id: &str,
        options: Vec<(String, String)>,
        current: String,
        p: Palette,
        on_pick: impl Fn(&mut EditingStage, &str, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.choice_field(id, options, current, None, true, p, on_pick, cx)
    }

    /// 下拉：`shown` 代替选中项的名称显示在按钮上
    #[allow(clippy::too_many_arguments)]
    pub(super) fn choice_field(
        &self,
        id: &str,
        options: Vec<(String, String)>,
        current: String,
        shown: Option<String>,
        filled: bool,
        p: Palette,
        on_pick: impl Fn(&mut EditingStage, &str, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label =
            shown.or_else(|| options.iter().find(|(_, value)| *value == current).map(|(label, _)| label.clone())).unwrap_or_default();
        let anchor = format!("select:{id}");
        let on_pick: PickCallback = Rc::new(on_pick);
        let choice = Choice { anchor: anchor.clone(), options, current, on_pick };

        div()
            .h_flex()
            .child(drop_button(SharedString::from(anchor.clone()), label, filled, p).max_w_full().child(self.measure(&anchor)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.menu = Some(Menu::Choice(choice.clone()));
                    cx.notify();
                }),
            ))
            .into_any_element()
    }

    /// 打开待显示的确认框：统一用 `ui::dialog::confirm`
    pub(super) fn show_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else { return };
        let store = self.store.read(cx);
        let edit: Option<Edit> = store.current_edit();
        let cut = store.canvas_board.as_ref().and(edit.as_ref()).map(|e| (e.key.clone(), e.revision));
        let layout_duration = self.snapshot(cx).1.duration;
        let quote = store.editing.quote.clone();
        let rate = quote.as_ref().map_or(0, |q| q.credits_per_minute);
        let pending = store.pending_transcription().map(str::to_owned);
        let entity = self.store.clone();

        let (title, text, ok, danger) = match dialog {
            Dialog::DeleteCut => (
                t("agent.editing.deleteCutTitle"),
                t_with("agent.editing.deleteCutText", &[("name", edit.as_ref().map(|edit| edit.name.clone()).unwrap_or_default())]),
                t("agent.editing.deleteCut"),
                true,
            ),
            Dialog::Transcribe if pending.is_some() => {
                (t("canvasCuts.speechResume"), t("canvasCuts.speechConfirm"), t("canvasCuts.speechWrite"), false)
            }
            Dialog::Transcribe => {
                let credits =
                    quote.map_or(0, |quote| ((layout_duration / 60.0) * quote.credits_per_minute as f64 - 1e-9).ceil().max(1.0) as i64);

                (
                    t("agent.editing.transcribeTitle"),
                    t_with(
                        "agent.editing.transcribeText",
                        &[("seconds", format!("{}", layout_duration.round() as i64)), ("credits", credits.to_string())],
                    ),
                    t_with("agent.editing.transcribeConfirm", &[("credits", credits.to_string())]),
                    false,
                )
            }
        };

        crate::ui::dialog::confirm(
            cx,
            crate::ui::dialog::Confirm {
                title: title.into(),
                text: text.into(),
                ok: ok.into(),
                danger,
                on_ok: Rc::new(move |_, cx| match dialog {
                    Dialog::DeleteCut => entity.update(cx, |store, cx| {
                        if let Some((key, revision)) = &cut
                            && !store.current_edit().is_some_and(|e| e.key == *key && e.revision == *revision)
                        {
                            store.notify_editing(t("canvasCuts.review"), false, cx);
                            return;
                        }
                        store.delete_cut(cx);
                    }),
                    Dialog::Transcribe => {
                        if let Some(edit) = &edit {
                            entity.update(cx, |store, cx| store.transcribe(edit, layout_duration, rate, pending.as_deref(), cx));
                        }
                    }
                }),
            },
        );
    }
}
