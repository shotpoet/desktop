//! 三步弹窗的外壳：顶部的步骤、中间的内容与底部的操作

use super::*;
use crate::canvas::photo::bar;
use crate::ui::wash::Wash as _;
use crate::ui::{
    dialog::{self, modal},
    motion, tooltip,
};

const WIDTH: f32 = 1024.;
const HEIGHT: f32 = 738.;
const HEAD: f32 = 94.;
const FOOT: f32 = 64.;

/// 弹窗底部的按钮，`strong` 为主按钮
pub(super) fn press(id: &'static str, label: String, strong: bool, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(36.))
        .px(px(24.))
        .gap(px(6.))
        .rounded(px(8.))
        .t_body()
        .map(|d| if strong { d.bg(p.primary).text_color(p.inverse) } else { d.bg(p.surface_hover).text_color(p.primary) })
        .when(!enabled, |d| d.opacity(0.36))
        .when(enabled, |d| {
            d.cursor_pointer().map(|d| if strong { d.hover(|d| d.opacity(0.88)) } else { d.wash_press(p.surface_pressed, p.border) })
        })
        .child(label)
}

/// 图标加文字的浅色按钮，高 24 或 36
pub(super) fn link(id: impl Into<ElementId>, glyph: &str, label: String, height: f32, enabled: bool, p: Palette) -> Stateful<Div> {
    let small = height < 30.;
    div()
        .id(id)
        .h_flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(height))
        .px(px(if small { 6. } else { 8. }))
        .gap(px(if small { 4. } else { 6. }))
        .rounded(px(8.))
        .text_color(p.primary)
        .map(|d| if small { d.t_caption() } else { d.t_body() })
        .when(!enabled, |d| d.opacity(0.36))
        .when(enabled, |d| d.cursor_pointer().wash_press(p.surface_hover, p.surface_pressed))
        .child(icon(glyph, if small { 16 } else { 20 }, if small { p.secondary } else { p.primary }))
        .child(label)
}

pub(super) fn square(id: impl Into<ElementId>, glyph: &str, side: f32, label: String, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded(px(8.))
        .when(!enabled, |d| d.opacity(0.36))
        .when(enabled, |d| d.cursor_pointer().wash_press(p.surface_hover, p.surface_pressed))
        .child(icon(glyph, if side < 30. { 16 } else { 20 }, p.primary))
        .tooltip(tooltip::text(label))
}

/// 勾选标记，16 见方。`round` 为圆角，`state` 为空时是部分选中
pub(super) fn tick(state: Option<bool>, enabled: bool, round: f32, p: Palette) -> Div {
    let on = state != Some(false);
    div().flex().flex_none().items_center().justify_center().size(px(16.)).rounded(px(round)).map(|d| {
        if on && enabled {
            d.bg(p.primary).child(icon(if state.is_none() { "minus" } else { "check" }, 12, p.inverse))
        } else {
            d.border_1().border_color(if enabled { p.border_strong } else { p.border }).bg(if enabled { p.surface } else { p.background })
        }
    })
}

impl Canvas {
    /// 打开弹窗时停在第一个没有完成的步骤
    pub(super) fn story_step(&self, script: &str, doc: &Value) -> usize {
        let track = self.story_track(script, doc, None);
        track.stages.iter().position(|stage| *stage == super::progress::Stage::Current).unwrap_or(2)
    }

    pub(super) fn go_step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.inspector.sheet.as_mut().filter(|sheet| !sheet.closing && !sheet.composing(cx)) else { return };
        sheet.step = step;
        sheet.cell = None;
        sheet.writing = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn confirm_step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &self.inspector.sheet else { return };
        let node = sheet.node.clone();
        self.inspector.progress.confirm(&node, step);
        if step < 3 { self.go_step(step, window, cx) } else { dialog::leave_in(window, cx, Self::end_script) }
    }

    /// 关掉最上面的一层：单元格、资料或提示词，都没有打开时关闭弹窗
    pub(super) fn leave_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.inspector.sheet.as_mut().filter(|sheet| !sheet.composing(cx)) else { return };
        if !sheet.closing && (sheet.cell.take().is_some() || sheet.writer.take().is_some() || sheet.card.take().is_some()) {
            self.focus.focus(window, cx);
            return cx.notify();
        }
        dialog::leave_in(window, cx, Self::end_script);
    }

    pub(in crate::canvas) fn script_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.inspector.sheet.as_ref().is_some_and(|sheet| sheet.composing(cx)) {
            return;
        }
        if key.key == "escape" {
            if self.inspector.batch.is_some() { dialog::leave_in(window, cx, Self::close_batch) } else { self.leave_layer(window, cx) }
        } else if key.key == "z"
            && (key.modifiers.platform || key.modifiers.control)
            && !key.modifiers.alt
            && self.inspector.batch.is_none()
        {
            self.step_script(!key.modifiers.shift, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// 菜单关闭后焦点回到正在编辑的提示词
    pub(in crate::canvas::inspector) fn script_field(&self) -> Option<&Entity<TextareaState>> {
        self.inspector.sheet.as_ref()?.writer.as_ref().map(|writer| &writer.image.state)
    }

    fn script_notice(&self, edit: &Edit, p: Palette, cx: &Context<Self>) -> Option<Div> {
        if edit.waiting() {
            return Some(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .mx(px(16.))
                    .mb(px(12.))
                    .p(px(8.))
                    .pl(px(12.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .child(div().flex_1().t_body().text_color(p.warning).child(t("canvasInspector.retrying")))
                    .child(
                        button::outline("discard-edits", t("canvas.composer.discard"))
                            .small()
                            .disabled(self.busy || self.loading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.inspector.active.as_ref().is_some_and(Edit::waiting) {
                                    this.resolve_edit(false, window, cx);
                                }
                            })),
                    ),
            );
        }
        edit.save_error.is_some().then(|| div().flex_none().mx(px(16.)).mb(px(12.)).child(self.conflict(edit, cx)))
    }

    pub(in crate::canvas) fn script_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let node = self.inspector.sheet.as_ref()?.node.clone();
        let Some(node) = self.node(&node).filter(|n| !self.read_only && n["script"].is_object()).cloned() else {
            self.inspector.sheet = None;
            return None;
        };
        if self.inspector.active.as_ref().is_none_or(|edit| !edit.matches(&node) || !self.inspector.sheet.as_ref().unwrap().matches(edit)) {
            self.inspector.sheet = None;
            self.inspector.menu = None;
            return None;
        }
        self.bind_editor(&node, window, cx);
        self.sync_fields(window, cx);
        if self.inspector.batch.is_some() {
            return None;
        }
        self.load_pictures(&node, cx);
        let sheet = self.inspector.sheet.as_ref()?;
        let edit = self.inspector.active.as_ref()?;
        let doc = &edit.value["script"];
        let p = cx.theme();
        let view = window.viewport_size();
        let (width, height) = (WIDTH.min(f32::from(view.width) - 32.), HEIGHT.min(f32::from(view.height) - 32.));
        let track = self.story_track(&sheet.node, doc, Some(sheet.step));
        let target = cx.weak_entity();
        let marks = steps::header(track, sheet.step, p, window, cx, move |step, window, cx| {
            let _ = target.update(cx, |this, cx| this.go_step(step, window, cx));
        });
        let status = (edit.saving > 0).then(|| t(if sheet.closing { "canvasDocument.closing" } else { "canvasDocument.saving" }));
        let mut tools = div().absolute().right(px(16.)).top(px(16.)).h_flex().items_center().gap(px(4.));
        tools = tools.children(status.map(|status| div().mr(px(8.)).t_caption().text_color(p.secondary).child(status)));
        for (glyph, label, enabled) in
            [("undo", "canvas.history.undo", !sheet.before.is_empty()), ("redo", "canvas.history.redo", !sheet.after.is_empty())]
        {
            tools = tools.child(
                square(glyph, glyph, 32., t(label), enabled, p)
                    .when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| this.step_script(glyph == "undo", window, cx)))),
            );
        }
        let header = div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(HEAD))
            .pt(px(24.))
            .flex()
            .justify_center()
            .child(div().absolute().left(px(16.)).top(px(16.)).child(self.script_title(sheet, doc, p, cx)))
            .child(marks)
            .child(tools);
        let room = height - HEAD - FOOT;
        let (body, lead, action) = match sheet.step {
            0 => (self.shots_page(sheet, doc, room, p, cx), self.shots_lead(doc, p, cx), None),
            1 => {
                let missing = self.missing_assets(&sheet.node, doc);
                let action = (missing.drawable > 0 && self.owner()).then(|| {
                    press("story-draw", t("desktop.canvas.board.drawAll"), true, !edit.keep(), p).on_click(cx.listener(
                        |this, _, window, cx| {
                            if let Some(node) = this.inspector.sheet.as_ref().map(|sheet| sheet.node.clone()) {
                                this.open_batch(&node, batch::Kind::Assets, None, window, cx);
                            }
                        },
                    ))
                });
                (self.assets_page(sheet, doc, p, window, cx), self.assets_lead(&missing, p), action)
            }
            _ => {
                let ready = self.ready_shots(sheet, doc);
                let count = ready.iter().filter(|part| sheet.chosen.as_ref().is_none_or(|chosen| chosen.contains(*part))).count();
                let action = (count > 0).then(|| {
                    press("story-compose", t("desktop.canvas.board.compose.action"), true, true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.compose_shots(cx)))
                });
                (self.prompts_page(sheet, doc, room, p, cx), div().into_any_element(), action)
            }
        };
        let at = sheet.step;
        let closing = sheet.closing;
        let onward = action.is_none();
        let next =
            press("story-next", t(if at < 2 { "desktop.canvas.board.next" } else { "desktop.canvas.board.done" }), onward, !closing, p)
                .when(!closing, |d| d.on_click(cx.listener(move |this, _, window, cx| this.confirm_step(at + 1, window, cx))));
        let footer = div()
            .flex_none()
            .w_full()
            .h(px(FOOT))
            .px(px(16.))
            .h_flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(lead))
            .child(
                press("story-close", t(if closing { "canvasDocument.keepOpen" } else { "common.close" }), false, true, p)
                    .on_click(cx.listener(|_, _, window, cx| dialog::leave_in(window, cx, Self::end_script))),
            )
            .child(next)
            .children(action);
        let panel = div()
            .id("story-dialog")
            .w(px(width))
            .h(px(height))
            .v_flex()
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(header)
            .children(self.script_notice(edit, p, cx))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(motion::page(("story-page", at), body)))
            .child(footer);
        // 上层弹窗与主弹窗同级，菜单才能接收指针事件
        let card = self.card_view(sheet, doc, p, window, cx);
        let writer = self.writer_view(sheet, edit, p, window, cx);
        let target = cx.weak_entity();
        let main = div().id("story-modal").child(modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |this, cx| this.leave_layer(window, cx));
        }));
        Some(div().child(main).children(card).children(writer).into_any_element())
    }

    fn script_title(&self, sheet: &Sheet, doc: &Value, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let title = string(&doc["title"]).trim();
        let blank = title.is_empty();
        div()
            .id("story-title")
            .relative()
            .max_w(px(300.))
            .h(px(32.))
            .px(px(8.))
            .ml(px(-8.))
            .h_flex()
            .items_center()
            .rounded(px(8.))
            .cursor_text()
            .wash(p.surface_hover)
            .t_body_strong()
            .text_color(if blank { p.tertiary } else { p.primary })
            .child(div().truncate().child(if blank { t("desktop.canvas.board.untitled") } else { title.to_owned() }))
            .on_click(cx.listener(|this, _, window, cx| this.start_cell("", "", "title", window, cx)))
            .children(self.cell_editor(sheet, "", "", "title", (300., 64.), p, cx))
    }

    /// 正在编辑的单元格：在原位浮出的输入框
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cell_editor(
        &self,
        sheet: &Sheet,
        group: &str,
        part: &str,
        field: &str,
        (w, h): (f32, f32),
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let bound = sheet.cell.as_ref().filter(|bound| bound.group == group && bound.part == part && bound.field == field)?;
        let field = div()
            .id("story-cell")
            .absolute()
            .top(px(-1.))
            .left(px(-1.))
            .w(px(w))
            .h(px(h))
            .p(px(4.))
            .rounded(px(10.))
            .bg(p.surface)
            .border_1()
            .border_color(p.accent)
            .shadow(p.popover())
            .occlude()
            .text_color(p.primary)
            .t_body()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if let Some(sheet) = this.inspector.sheet.as_mut().filter(|sheet| !sheet.composing(cx)) {
                    sheet.cell = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .child(Textarea::new(&bound.state).appearance(false).bordered(false).h(px(h - 10.)))
            .with_animation("story-cell-in", Animation::new(Duration::from_millis(220)).with_easing(motion::cubic_out), |d, t| {
                d.opacity(t)
            });
        Some(deferred(field).with_priority(12).into_any_element())
    }

    pub(super) fn open_entries(
        &mut self,
        entries: Vec<menu::Entry>,
        width: f32,
        at: Bounds<Pixels>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|_| MenuView::new(entries, width).max_height(320.));
        self.show_inspector_menu(at, view, window, cx);
        self.inspector.menu_place = place;
    }

    /// 读取角色、场景与分镜的画面
    pub(super) fn load_pictures(&self, node: &Value, cx: &mut Context<Self>) {
        let script = key(node);
        let doc = &node["script"];
        let parts = progress::elements(doc).map(|element| self.element_picture(script, element));
        let shots = array(&doc[SHOTS]).iter().map(|shot| self.shot_picture(script, id(shot), false));
        let paths: Vec<_> = parts.chain(shots).filter_map(|picture| picture.path().map(str::to_owned)).collect();
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
    }

    pub(super) fn row_action(
        &self,
        glyph: &'static str,
        label: String,
        enabled: bool,
        cx: &Context<Self>,
        apply: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> menu::Entry {
        bar::action(glyph, label, enabled, cx, apply)
    }
}
