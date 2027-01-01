//! 画布外框：顶栏、画布区的圆角描边、底部工具条、缩放菜单与空画布

use super::*;
use crate::account::{OpenCanvasAccount, OpenCanvasHelp};
use crate::ui::avatar::{Tone, avatar};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView};
use crate::ui::number::integer;
use crate::ui::popup::{Align, BoundsCell, Place, Side};
use crate::ui::switch::switch;
use gpui_kit::component::input::Input;

mod tabs;
pub(super) use tabs::remember;

/// 画布区距窗口左、右、下边缘的距离
pub(super) const INSET: f32 = 8.;
/// 画布区的圆角
const RADIUS: f32 = 20.;
/// 底部工具条与小地图距画布区左、下边缘的距离
const DOCK_LEFT: f32 = 12.;
const DOCK_BOTTOM: f32 = 14.;
pub(super) const DOCK_HEIGHT: f32 = 36.;

/// 顶栏的图标按钮：32 见方、圆角 8
pub(super) fn bar_button(id: impl Into<ElementId>, glyph: &str, tip: String, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .when(on, |button| button.bg(p.surface_hover))
        .hover(|button| button.bg(p.surface_hover))
        .active(|button| button.bg(p.surface_pressed))
        .child(icon(glyph, 20, if on { p.primary } else { p.secondary }))
        .tooltip(ui::tooltip::text(tip))
}

fn rule(height: f32, p: Palette) -> Div {
    div().w(px(1.)).h(px(height)).flex_none().bg(p.border)
}

/// 画布区圆角外的补色与描边，盖在画布内容之上
pub(super) fn corners(p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let near = RADIUS * (1. - 0.5523);
            let corners = [
                (bounds.left(), bounds.top(), 1., 1.),
                (bounds.right(), bounds.top(), -1., 1.),
                (bounds.left(), bounds.bottom(), 1., -1.),
                (bounds.right(), bounds.bottom(), -1., -1.),
            ];
            for (x, y, dx, dy) in corners {
                let at = |a: f32, b: f32| point(x + px(a * dx), y + px(b * dy));
                let mut path = PathBuilder::fill();
                path.move_to(at(0., 0.));
                path.line_to(at(RADIUS, 0.));
                path.cubic_bezier_to(at(0., RADIUS), at(near, 0.), at(0., near));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, p.surface);
                }
            }
            window.paint_quad(outline(bounds, p.border, BorderStyle::Solid).corner_radii(px(RADIUS)).border_widths(px(1.)));
        },
    )
    .absolute()
    .inset_0()
}

impl Canvas {
    /// 菜单项的回调
    pub(super) fn action(
        &self,
        cx: &Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.weak_entity();

        move |window, cx| {
            let _ = this.update(cx, |this, cx| run(this, window, cx));
        }
    }

    /// 在 `anchor` 旁打开菜单
    pub(super) fn list_menu(&mut self, anchor: BoundsCell, place: Place, width: f32, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let view = cx.new(|_| MenuView::new(entries, width).max_height(480.));
        let closed = cx.subscribe(&view, |this, view, _: &MenuEvent, cx| {
            if matches!(&this.controls.menu, Some(controls::Menu::List { view: shown, .. }) if *shown == view) {
                this.controls.menu = None;
            }
            cx.notify();
        });

        self.controls.menu = Some(controls::Menu::List { view, anchor, place, _closed: closed });
        cx.notify();
    }

    pub(super) fn topbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let ready = !self.board.is_empty();
        let lights = if window.is_fullscreen() { 0. } else { ui::TRAFFIC_LIGHTS };
        let edge = if p.dark { rgba(0xFFFFFF1A) } else { rgba(0x0000000A) };
        let mark = div()
            .id("board-close")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .bg(if p.dark { p.surface_pressed } else { p.inverse })
            .border_1()
            .border_color(edge)
            .shadow(p.badge())
            .cursor_pointer()
            .child(icon("logo", 26, p.primary))
            .tooltip(ui::tooltip::text(t("common.back")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.title.open_agent = None;
                this.close(cx);
            }));
        let left = div()
            .h_flex()
            .items_center()
            .min_w_0()
            .child(mark)
            .child(div().ml(px(12.)).min_w_0().child(self.board_title(p, cx)))
            .child(rule(16., p).mx(px(16.)))
            .child(self.board_tabs(p, cx));

        div()
            .h_flex()
            .items_center()
            .flex_none()
            .h(px(chrome::TITLE_BAR))
            .pl(px(if lights > 0. { lights + 16. } else { 16. }))
            .pr(px(12.))
            .bg(p.surface)
            .child(left)
            .child(div().flex_1().min_w(px(16.)).h_full().window_control_area(WindowControlArea::Drag))
            .child(self.bar_actions(ready, p, window, cx))
            .child(chrome::window_controls())
            .into_any_element()
    }

    /// 顶栏右侧：运行进度、团队、成员、积分，以及分享、帮助、快捷键、设置与账户
    fn bar_actions(&mut self, ready: bool, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut row = div().h_flex().items_center().flex_none().gap(px(8.));
        if !ready {
            return row;
        }
        if self.guest_notes.any() {
            row = row.child(button::outline("guest-notes", t("canvasGuest.title")).small().on_click(cx.listener(|this, _, window, cx| {
                if !this.denied && this.guest_notes.any() {
                    this.retain_rename(None, cx);
                    this.guest_notes.open = true;
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            })));
        }
        if self.guest {
            let access = if self.read_only { "canvas.share.view" } else { "canvas.share.edit" };
            row = row.child(div().t_caption().text_color(p.secondary).child(t(access))).when(self.sign_in, |d| {
                d.child(
                    button::primary("canvas-guest-sign-in", t("canvas.share.signIn"))
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.request_close(close::Destination::SignIn, None, cx))),
                )
            });
        }
        if self.owner() {
            row = row.children(self.run_control(window, cx));
            let team = self.store.read(cx).account.workspace.as_ref().map(|team| team.name.clone());
            row = row.children(team.map(|name| {
                div()
                    .id("canvas-team")
                    .h_flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(6.))
                    .max_w(px(140.))
                    .rounded(px(8.))
                    .t_caption()
                    .text_color(p.secondary)
                    .cursor_pointer()
                    .hover(|team| team.bg(p.surface_hover))
                    .child(icon("group", 16, p.secondary))
                    .child(div().min_w_0().truncate().child(name))
                    .on_click(cx.listener(|this, _, _, cx| this.open_team(cx)))
            }));
        }
        if !self.read_only {
            row = row.child(self.live_toolbar(window, cx));
        }
        if self.owner() {
            row = row.child(self.credits_button(p, window, cx)).child(rule(22., p).mx(px(8.)));
        }
        if self.owner() && (self.realtime() || self.store.read(cx).account.workspace.is_some()) {
            row = row.child(self.share_button(window, cx));
        }
        if self.owner() {
            row = row.child(
                bar_button("canvas-help", "nav-help", t("desktop.sidebar.help"), false, p).child(self.controls.help.track()).on_click(
                    cx.listener(|this, _, _, cx| {
                        let anchor = this.controls.help.clone();
                        this.store.update(cx, |_, cx| cx.emit(OpenCanvasHelp(anchor)));
                    }),
                ),
            );
        }
        row = row.child(
            bar_button("board-help", "keyboard", t("canvas.shortcuts.title"), self.panel == Some(Panel::Help), p)
                .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Help, window, cx))),
        );
        if self.owner() {
            row = row.child(self.settings_button(p, cx)).child(self.account_button(p, cx));
        }
        row
    }

    fn credits_button(&self, p: Palette, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let balance = ui::motion::tween_int(window, "canvas-credits", self.store.read(cx).spendable_credits());
        let active = matches!(self.controls.menu, Some(controls::Menu::Credits { .. }));

        div()
            .id("canvas-credits")
            .relative()
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(32.))
            .pl(px(7.))
            .pr(px(11.))
            .gap(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .bg(if active { p.surface_hover } else { p.surface })
            .cursor_pointer()
            .hover(|button| button.bg(p.surface_hover))
            .t_body_strong()
            .tabular()
            .text_color(p.secondary)
            .child(self.controls.credits.track())
            .child(icon("credit-solid", 16, p.accent))
            .child(integer(balance))
            .tooltip(ui::tooltip::text(t("common.credits")))
            .on_click(cx.listener(|this, _, _, cx| this.open_credits(cx)))
            .into_any_element()
    }

    /// 设置：本机资源库的同步状态有异常时带圆点
    fn settings_button(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let (status, warning) = store.library_status();
        let busy = store.sync.pending > 0 || store.sync.scanning;
        let tip = if warning || busy { status } else { t("desktop.canvas.settings") };

        bar_button("board-library", "nut", tip, false, p)
            .when(warning || busy, |button| {
                let color = if warning { p.warning } else { p.success };
                button.child(
                    div().absolute().top(px(4.)).right(px(4.)).size(px(7.)).rounded_full().border_1().border_color(p.surface).bg(color),
                )
            })
            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(OpenLibrary))))
            .into_any_element()
    }

    fn account_button(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let name = ui::account_name(&store.account.name, &store.account.email);

        div()
            .id("canvas-account")
            .relative()
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|button| button.bg(p.surface_hover))
            .child(self.controls.account.track())
            .child(avatar(28., &name, store.acct.avatar.clone(), Tone::Primary, p))
            .tooltip(ui::tooltip::text(t("nav.manageAccount")))
            .on_click(cx.listener(|this, _, _, cx| {
                let anchor = this.controls.account.clone();
                this.store.update(cx, |_, cx| cx.emit(OpenCanvasAccount(anchor)));
            }))
            .into_any_element()
    }

    /// 底部工具条的下边距：工具栏停靠在底部时让出位置
    pub(super) fn dock_bottom(&self) -> f32 {
        if self.tools.pinned("bottom") { toolbar::EDGE + toolbar::CROSS + 8. } else { DOCK_BOTTOM }
    }

    /// 底部工具条的左边距：工具栏停靠在左侧并与工具条重叠时让出位置
    pub(super) fn dock_left(&self) -> f32 {
        if self.tools.pinned("left") && self.toolbar_bottom() > self.size.1 - DOCK_BOTTOM - DOCK_HEIGHT - 8. {
            toolbar::EDGE + self.tools.cross() + 8.
        } else {
            DOCK_LEFT
        }
    }

    /// 底部工具条：指针工具、撤销与重做、连线、整理和缩放
    pub(super) fn controls(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let tool = |id: &'static str, glyph: &str, tip: String, color: Rgba| {
            div()
                .id(id)
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|button| button.bg(p.surface_hover))
                .active(|button| button.bg(p.surface_pressed))
                .child(icon(glyph, 20, color))
                .tooltip(ui::tooltip::text(tip))
        };
        let divide = || div().w(px(9.)).h(px(16.)).flex_none().flex().justify_center().child(rule(16., p));
        let step = |empty: bool| if empty { p.disabled } else { p.primary };
        let pointer = div()
            .id("board-pointer")
            .relative()
            .h_flex()
            .items_center()
            .flex_none()
            .w(px(58.))
            .h(px(32.))
            .pl(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|button| button.bg(p.surface_hover))
            .child(self.controls.pointer.track())
            .child(icon(if self.hand { "hand" } else { "select" }, 20, p.primary))
            .child(icon("chevron-down", 16, p.primary))
            .tooltip(ui::tooltip::text(t("canvas.header.tool")))
            .on_click(cx.listener(|this, _, _, cx| this.pointer_menu(cx)));
        let zoom = div()
            .id("board-actual")
            .relative()
            .h_flex()
            .items_center()
            .justify_between()
            .flex_none()
            .w(px(78.))
            .h(px(32.))
            .pl(px(12.))
            .pr(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|button| button.bg(p.surface_hover))
            .t_body()
            .tabular()
            .child(self.controls.zoom.track())
            .child(format!("{:.0}%", self.scale * 100.))
            .child(icon("chevron-down", 16, p.primary))
            .tooltip(ui::tooltip::text(t("canvas.hud.zoomLevel")))
            .on_click(cx.listener(|this, _, window, cx| this.zoom_menu(window, cx)));
        let wires = if self.tools.wires { "desktop.canvas.hideWires" } else { "desktop.canvas.showWires" };

        div()
            .id("board-view")
            .absolute()
            .left(px(self.dock_left()))
            .bottom(px(self.dock_bottom()))
            .h_flex()
            .items_center()
            .h(px(DOCK_HEIGHT))
            .px(px(4.))
            .gap(px(4.))
            .rounded(px(12.))
            .bg(p.background)
            .occlude()
            .child(pointer)
            .child(divide())
            .when(!self.read_only, |bar| {
                bar.child(
                    tool("board-undo", "undo", t("canvas.history.undo"), step(self.undo.is_empty() && !self.busy))
                        .on_click(cx.listener(|this, _, _, cx| this.history(true, cx))),
                )
                .child(
                    tool("board-redo", "redo", t("canvas.history.redo"), step(self.redo.is_empty() && !self.busy))
                        .on_click(cx.listener(|this, _, _, cx| this.history(false, cx))),
                )
                .child(divide())
            })
            .child(tool("board-wires", "link", t(wires), if self.tools.wires { p.primary } else { p.disabled }).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tools.wires = !this.tools.wires;
                    this.tools.save();
                    cx.notify();
                },
            )))
            .when(!self.read_only, |bar| {
                bar.child(
                    tool("board-tidy", "grid-view", t("canvas.header.tidy"), step(self.auto))
                        .when(!self.auto, |button| button.on_click(cx.listener(|this, _, _, cx| this.tidy(cx)))),
                )
            })
            .child(divide())
            .child(zoom)
            .into_any_element()
    }

    fn pointer_menu(&mut self, cx: &mut Context<Self>) {
        let entry = |hand: bool, glyph: &'static str, label: &str, key: &'static str| {
            let mut item = Item::new(t(label), self.action(cx, move |this, _, cx| this.choose_pointer(hand, cx)))
                .icon(glyph)
                .checked(self.hand == hand);
            item.trail = Some(key.into());
            Entry::Item(item)
        };
        let entries = vec![entry(false, "select", "canvas.header.select", "V"), entry(true, "hand", "canvas.header.hand", "H")];

        self.list_menu(self.controls.pointer.clone(), Place::new(Side::Above, Align::Start, 8.).menu(), 200., entries, cx);
    }

    /// 缩放菜单：可编辑的比例、常用比例、小地图与网格吸附
    pub(super) fn zoom_view(&self, input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = cx.theme();
        let row = |id: &'static str| {
            div()
                .id(id)
                .h_flex()
                .items_center()
                .h(px(36.))
                .mx(px(8.))
                .px(px(8.))
                .gap(px(8.))
                .rounded(px(12.))
                .t_body()
                .cursor_pointer()
                .hover(|row| row.bg(p.surface_hover))
        };
        let line = || div().h(px(1.)).mx(px(16.)).my(px(8.)).bg(p.border);
        let command = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
        let hint = |key: &str| div().ml_auto().t_caption().text_color(p.tertiary).child(format!("{command} {key}"));
        let toggle = |label: &str| div().h_flex().items_center().justify_between().h(px(36.)).px(px(16.)).t_body_strong().child(t(label));
        let map = self.action(cx, |this, _, cx| this.toggle_map(cx));
        let snap = self.action(cx, |this, _, cx| {
            this.tools.snap = !this.tools.snap;
            this.tools.save();
            cx.notify();
        });

        div()
            .w(px(312.))
            .v_flex()
            .pt(px(16.))
            .pb(px(8.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .child(div().px(px(16.)).t_body_strong().child(t("desktop.canvas.zoom")))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(36.))
                    .mx(px(16.))
                    .mt(px(12.))
                    .mb(px(12.))
                    .px(px(8.))
                    .rounded(px(9.))
                    .bg(p.background)
                    .t_small()
                    .child(div().flex_1().min_w_0().child(Input::new(input).appearance(false).bordered(false).px_0()))
                    .child(div().text_color(p.disabled).child("%")),
            )
            .child(
                row("zoom-in")
                    .child(icon("zoom-in", 20, p.primary))
                    .child(t("canvas.hud.zoomIn"))
                    .child(hint("+"))
                    .on_click(cx.listener(|this, _, window, cx| this.zoom_by(1.2, window, cx))),
            )
            .child(
                row("zoom-out")
                    .mt(px(1.))
                    .child(icon("zoom-out", 20, p.primary))
                    .child(t("canvas.hud.zoomOut"))
                    .child(hint("−"))
                    .on_click(cx.listener(|this, _, window, cx| this.zoom_by(1. / 1.2, window, cx))),
            )
            .child(row("zoom-fit").mt(px(1.)).child(icon("fit", 20, p.primary)).child(t("desktop.canvas.fit")).child(hint("0")).on_click(
                cx.listener(|this, _, window, cx| {
                    this.show(false, cx);
                    this.dismiss_control(window, cx);
                }),
            ))
            .child(line())
            .children([50, 100, 200].into_iter().enumerate().map(|(index, level)| {
                let current = (self.scale * 100.).round() as i32 == level;

                row(["zoom-50", "zoom-100", "zoom-200"][index])
                    .when(index > 0, |row| row.mt(px(1.)))
                    .pl(px(10.))
                    .justify_between()
                    .child(t_with("desktop.canvas.zoomTo", &[("value", format!("{level}%"))]))
                    .when(current, |row| row.child(icon("check", 16, p.accent)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.zoom(this.center(), level as f32 / 100., cx);
                        this.dismiss_control(window, cx);
                    }))
            }))
            .child(line())
            .when(self.size.0 >= 768., |menu| {
                menu.child(
                    toggle("desktop.canvas.map")
                        .child(switch("zoom-map", self.tools.minimap, window, cx, move |_, window, cx| map(window, cx))),
                )
            })
            .when(!self.read_only, |menu| {
                menu.child(
                    toggle("desktop.canvas.snap")
                        .child(switch("zoom-snap", self.tools.snap, window, cx, move |_, window, cx| snap(window, cx))),
                )
            })
    }

    fn zoom_by(&mut self, factor: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom(self.center(), self.scale * factor, cx);
        self.sync_zoom(window, cx);
    }

    /// 右上角展开对话面板的按钮
    pub(super) fn assistant_entry(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let button = div()
            .id("board-agent")
            .h_flex()
            .items_center()
            .h(px(36.))
            .pl(px(12.))
            .pr(px(16.))
            .gap(px(8.))
            .rounded_full()
            .bg(p.accent)
            .text_color(p.on_image)
            .t_body_strong()
            .cursor_pointer()
            .occlude()
            .hover(|button| button.opacity(0.9))
            .child(icon("assistant", 20, p.on_image))
            .child(t("desktop.canvas.agent"))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_assistant(cx)));

        div()
            .absolute()
            .top(px(INSET))
            .right(px(self.inspector_width() + INSET))
            .child(ui::motion::enter("board-agent-enter", 0, button))
            .into_any_element()
    }

    /// 空画布：提示与四个快捷入口，居中于工具栏与右侧面板之间
    pub(super) fn empty_board(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let (width, height) = self.visible_size();
        let left = if self.tools.pinned("left") { toolbar::EDGE + self.tools.cross() } else { 0. };
        let room = (width - left).max(1.);
        let audio = self.realtime() && self.new_audio_operation().is_some();
        let script = if self.realtime() { "script" } else { "text" };
        let entries = [
            (self.realtime(), "agent-script", "desktop.canvas.start.script", script),
            (true, "image-spark", "desktop.canvas.start.image", "image"),
            (true, "video-spark", "desktop.canvas.start.video", "video"),
            (audio, "audio-spark", "desktop.canvas.start.audio", "audio"),
        ]
        .into_iter()
        .filter(|entry| entry.0)
        .collect::<Vec<_>>();
        let columns = if room >= entries.len() as f32 * 176. + 16. { entries.len() } else { 2 };
        let cards = entries.into_iter().enumerate().map(|(index, (_, glyph, label, kind))| {
            ui::motion::enter(
                ("board-start", index),
                index + 1,
                div()
                    .id(SharedString::from(format!("board-start-{kind}")))
                    .v_flex()
                    .items_center()
                    .w(px(160.))
                    .h(px(120.))
                    .pt(px(31.))
                    .gap(px(12.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .t_body()
                    .text_color(p.secondary)
                    .cursor_pointer()
                    .occlude()
                    .hover(|card| card.bg(p.surface_hover))
                    .child(icon(glyph, 24, p.secondary))
                    .child(t(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sources.clear();
                        this.anchor = None;
                        this.create(kind, None, cx);
                    })),
            )
        });
        let hint = div().v_flex().items_center().gap(px(16.)).text_color(p.secondary).child(icon("drop-in", 40, p.secondary)).child(
            div()
                .text_size(px(20.))
                .line_height(px(32.))
                .font_weight(FontWeight::MEDIUM)
                .text_center()
                .child(t("desktop.canvas.start.hint")),
        );

        div()
            .absolute()
            .left(px(left))
            .w(px(room))
            .top(px((height / 2. - 144.).max(56.)))
            .v_flex()
            .items_center()
            .gap(px(32.))
            .child(ui::motion::enter("board-start-hint", 0, hint))
            .child(div().h_flex().flex_wrap().justify_center().gap(px(16.)).max_w(px(columns as f32 * 176. - 16. + 1.)).children(cards))
            .into_any_element()
    }
}
