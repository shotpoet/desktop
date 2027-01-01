//! 文本节点的书写：节点内的文稿、上方的格式条、展开后的文稿，以及卡片下方的继续创作条

use super::*;
use crate::canvas::{
    layout::{Rect, media},
    photo::bar,
    toolbar::between,
};
use crate::stages::script::{BOLD, Editor, EditorEvent, ITALIC, Look, Model, bind_keys};
use crate::ui::wash::Wash as _;
use crate::ui::{dialog, motion};

/// 格式条与卡面的间距
const ABOVE: f32 = 20.;
/// 继续创作条与卡面的间距
const BELOW: f32 = 16.;
const SHEET: (f32, f32) = (632., 670.);
const SAVE_AFTER: Duration = Duration::from_millis(800);
/// 可以从文本继续创作的图片分类与图标
const MAKES: [(&str, &str); 3] = [("character", "user-circle"), ("scene", "asset-scene"), ("prop", "box-3d")];

pub(super) struct Writing {
    editor: Entity<Editor>,
    scroll: ScrollHandle,
    /// 最近一次与输入状态同步的正文
    synced: SharedString,
    /// 编辑器最近一次导出的正文，相同时表示没有改动
    written: String,
    expanded: bool,
    style: BoundsCell,
    _events: [Subscription; 2],
}

/// 继续创作条：触发按钮的位置与上次选择的分类
#[derive(Default)]
pub(super) struct Make {
    anchor: BoundsCell,
    category: Option<&'static str>,
}

impl Writing {
    pub(super) fn composing(&self, cx: &App) -> bool {
        self.editor.read(cx).composing()
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.editor.read(cx).focus_handle().clone();
        focus.focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.editor.read(cx).focus_handle().is_focused(window)
    }

    /// 节点内的文稿，留白与未编辑时一致
    pub(super) fn face(&self, pad: f32, cx: &App) -> Option<(Stateful<Div>, &ScrollHandle)> {
        if self.expanded {
            return None;
        }
        Some((page(&self.editor, px(pad), px(pad), cx), &self.scroll))
    }
}

/// 点在文字以外的留白时，光标落到最近的位置
fn page(editor: &Entity<Editor>, x: Pixels, y: Pixels, _: &App) -> Stateful<Div> {
    let target = editor.clone();
    div()
        .id("writing-page")
        .size_full()
        .cursor_text()
        .px(x)
        .py(y)
        .child(editor.clone())
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            window.prevent_default();
            target.update(cx, |editor, cx| editor.press(event, window, cx));
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

fn style_name(model: &Model) -> &'static str {
    if model.heading_active(1) {
        "title"
    } else if model.heading_active(2) || model.heading_active(3) {
        "heading"
    } else if model.quote_active() {
        "quote"
    } else {
        "body"
    }
}

fn set_style(model: &mut Model, style: &str) {
    if model.quote_active() != (style == "quote") {
        model.toggle_quote();
    }
    match style {
        "title" if !model.heading_active(1) => model.toggle_heading(1),
        "heading" if !model.heading_active(2) => model.toggle_heading(2),
        "body" | "quote" => {
            if let Some(level) = (1..=3).find(|level| model.heading_active(*level)) {
                model.toggle_heading(level);
            }
        }
        _ => {}
    }
}

impl Edit {
    /// 保存状态显示为失败时返回原因
    fn save_notice(&self) -> Option<String> {
        if self.too_long() {
            return Some(t("desktop.canvas.writing.tooLong"));
        }
        self.save_error.is_some().then(|| t("canvas.text.saveFailed"))
    }
}

/// 存为 `.md` 文件，名称里不能用于文件名的字符换成连字符
pub(super) fn save_markdown(name: &str, text: &str, cx: &mut Context<Canvas>) {
    let name: String =
        name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '-' } else { c }).collect();
    crate::account::save_file(cx, &format!("{name}.md"), text.as_bytes().to_vec());
}

impl Canvas {
    fn writing(&self) -> Option<&Writing> {
        self.inspector.active.as_ref()?.writing.as_ref().filter(|_| self.inspector.inline.is_some())
    }

    /// 正在节点内书写时，标题让位给格式条
    pub(in crate::canvas) fn writing_node(&self, node: &Value) -> bool {
        self.writing().is_some() && self.inspector.active.as_ref().is_some_and(|edit| edit.matches(node))
    }

    /// 弹出菜单关闭后，焦点回到正在书写的文稿或画布
    pub(super) fn refocus(&self, window: &mut Window, cx: &mut App) {
        match self.writing() {
            Some(writing) => writing.focus(window, cx),
            None => match self.script_field() {
                Some(field) => field.update(cx, |field, cx| field.focus(window, cx)),
                None => self.focus.focus(window, cx),
            },
        }
    }

    pub(super) fn begin_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        bind_keys(cx);
        let Some(edit) = self.inspector.active.as_mut() else { return };
        self.inspector.handwritten.insert(edit.key.clone());
        let synced = edit.editor.read(cx).value();
        let scroll = ScrollHandle::new();
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(t("desktop.canvas.writing.placeholder"), scroll.clone(), cx);
            editor.load_lines(&synced, cx);
            editor
        });
        let events = cx.subscribe_in(&editor, window, |this, _, event: &EditorEvent, window, cx| match event {
            EditorEvent::Finish => this.end_writing(window, cx),
            EditorEvent::Changed => this.sync_writing(window, cx),
            _ => {}
        });
        let focus = editor.read(cx).focus_handle().clone();
        let blur = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            if this.inspector.menu.is_none() && !this.writing().is_some_and(|writing| writing.expanded) {
                this.finish_inline(window, cx);
            }
        });
        editor.update(cx, |editor, cx| editor.start(None, window, cx));
        let written = editor.read(cx).lines();
        edit.writing =
            Some(Writing { editor, scroll, synced, written, expanded: false, style: BoundsCell::default(), _events: [events, blur] });
    }

    fn leave_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_inline(window, cx);
        self.focus.focus(window, cx);
    }

    /// 展开时先播放弹窗的消失动画
    fn end_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expanded = self.inspector.active.as_ref().is_some_and(|edit| edit.writing.as_ref().is_some_and(|writing| writing.expanded));
        if expanded { dialog::leave_in(window, cx, Self::leave_writing) } else { self.leave_writing(window, cx) }
    }

    fn sync_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(edit) = self.inspector.active.as_mut() else { return };
        let Some(writing) = edit.writing.as_mut() else { return };
        let text = writing.editor.read(cx).lines();
        if text == writing.written {
            return;
        }
        writing.written = text.clone();
        edit.editor.update(cx, |state, cx| state.set_value(text, window, cx));
        writing.synced = edit.editor.read(cx).value();
        let expanded = writing.expanded;
        edit.capture_text(cx);
        if expanded {
            self.save_writing(cx);
        }
    }

    /// 展开后停顿片刻即保存，节点内的文稿在结束编辑时保存
    fn save_writing(&mut self, cx: &mut Context<Self>) {
        self.inspector.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.flush_inspector(cx));
        }));
    }

    /// 绘制之前更新文稿的字号，并载入队友改动后的正文
    pub(in crate::canvas) fn arrange_writing(&mut self, cx: &mut Context<Self>) {
        let factor = self.text_scale();
        let Some(edit) = self.inspector.active.as_mut() else { return };
        let Some(writing) = edit.writing.as_mut() else { return };
        let (look, factor) = if writing.expanded { (Look::Sheet, 1.) } else { (Look::Card, factor) };
        let value = edit.editor.read(cx).value();
        let changed = value != writing.synced && !writing.composing(cx);
        writing.editor.update(cx, |editor, cx| {
            editor.arrange(look, factor, cx);
            if changed {
                editor.load_lines(&value, cx);
            }
        });
        if changed {
            writing.written = writing.editor.read(cx).lines();
            writing.synced = value;
        }
    }

    fn expand_writing(&mut self, expanded: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = self.inspector.active.as_mut().and_then(|edit| edit.writing.as_mut()) else { return };
        writing.expanded = expanded;
        writing.scroll.set_offset(point(px(0.), px(0.)));
        writing.focus(window, cx);
        if expanded {
            self.save_writing(cx);
        }
        cx.notify();
    }

    fn write(&mut self, action: impl FnOnce(&mut Model), window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = self.writing() else { return };
        writing.focus(window, cx);
        writing.editor.clone().update(cx, |editor, cx| editor.apply(action, cx));
    }

    fn style_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = self.writing() else { return };
        let at = writing.style.get();
        let current = style_name(&writing.editor.read(cx).model);
        let entries = ["body", "title", "heading", "quote"].map(|style| {
            let target = cx.entity().downgrade();
            menu::Entry::Item(
                menu::Item::new(t(&format!("desktop.canvas.writing.{style}")), move |window, cx| {
                    let _ = target.update(cx, |this, cx| this.write(|model| set_style(model, style), window, cx));
                })
                .checked(style == current),
            )
        });
        let menu = cx.new(|_| MenuView::new(entries.to_vec(), 170.));
        self.show_inspector_menu(at, menu, window, cx);
        self.inspector.menu_place = Some(Place::new(Side::Below, Align::Start, 10.).menu());
    }

    /// 样式下拉、粗体、斜体、分割线与展开，返回条与宽度
    fn format_bar(&self, writing: &Writing, window: &Window, p: Palette, cx: &Context<Self>) -> (AnyElement, f32) {
        let model = &writing.editor.read(cx).model;
        let name = t(&format!("desktop.canvas.writing.{}", style_name(model)));
        let run = window.text_style().to_run(name.len());
        let text = f32::from(window.text_system().layout_line(name.clone(), px(14.), &[run], None).width).ceil();
        let select = (text + 64.).max(92.);
        let mark = |id: &'static str, glyph: &str, key: &str, bit: u8| {
            bar::glyph(id, glyph, t(key), model.mark_active(bit), true, p)
                .on_click(cx.listener(move |this, _, window, cx| this.write(|model| model.toggle_mark(bit), window, cx)))
        };
        let (expand, tip) = if writing.expanded { ("shrink", "collapse") } else { ("expand-sm", "expand") };
        let expanded = writing.expanded;
        let view = bar::bar("text-format", p)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("text-style")
                    .relative()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .w(px(select))
                    .h(px(32.))
                    .px(px(8.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .child(writing.style.track())
                    .child(icon("text", 20, p.primary))
                    .child(div().flex_1().min_w_0().truncate().t_body().child(name))
                    .child(icon("chevron-down", 16, p.primary))
                    .on_click(cx.listener(|this, _, window, cx| this.style_menu(window, cx))),
            )
            .child(bar::rule(p))
            .child(mark("text-bold", "format-bold", "desktop.canvas.writing.bold", BOLD))
            .child(mark("text-italic", "format-italic", "desktop.canvas.writing.italic", ITALIC))
            .child(
                bar::glyph("text-rule", "minus", t("desktop.canvas.writing.rule"), false, true, p)
                    .on_click(cx.listener(|this, _, window, cx| this.write(Model::insert_rule, window, cx))),
            )
            .child(bar::rule(p))
            .child(
                bar::glyph("text-expand", expand, t(&format!("desktop.canvas.writing.{tip}")), false, true, p)
                    .on_click(cx.listener(move |this, _, window, cx| this.expand_writing(!expanded, window, cx))),
            )
            .into_any_element();
        (view, select + 178.)
    }

    /// 节点内书写时代替工具条的格式条
    pub(in crate::canvas) fn writing_bar(&self, card: Rect, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let writing = self.writing()?;
        if writing.expanded {
            return Some(div().into_any_element());
        }
        let area = self.overlay_area();
        let (view, w) = self.format_bar(writing, window, cx.theme(), cx);
        let x = between(card.x + (card.w - w) / 2., area.x, area.x + area.w - w);
        let y = between(card.y - ABOVE - bar::BAR, area.y, area.y + area.h - bar::BAR);
        Some(rise("text-format-bar", x, y, 8., view, cx))
    }

    /// 展开后的文稿
    pub(in crate::canvas) fn writing_sheet(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let writing = self.writing().filter(|writing| writing.expanded)?;
        let edit = self.inspector.active.as_ref()?;
        let p = cx.theme();
        let view = window.viewport_size();
        let name = string(&edit.value["name"]).trim();
        let title = if name.is_empty() { t("canvas.labels.text") } else { name.to_owned() };
        let (format, _) = self.format_bar(writing, window, p, cx);
        let (glyph, color, state) = match edit.save_notice() {
            Some(reason) => ("info", p.warning, reason),
            None if edit.dirty() || edit.saving > 0 => ("sync", p.secondary, t("desktop.canvas.writing.saving")),
            None => ("cloud-check", p.secondary, t("desktop.canvas.writing.saved")),
        };
        let panel = div()
            .id("writing-sheet")
            .v_flex()
            .w(px(SHEET.0).min(view.width - px(32.)))
            .h(px(SHEET.1).min(view.height - px(32.)))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex_none()
                    .h(px(69.))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .pl(px(24.))
                    .pr(px(22.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div().min_w_0().truncate().text_size(px(17.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(title),
                    )
                    .child(
                        bar::glyph("writing-close", "close", t("common.close"), false, true, p)
                            .on_click(cx.listener(|this, _, window, cx| this.end_writing(window, cx))),
                    ),
            )
            .child(div().flex_none().h_flex().pt(px(8.)).pl(px(28.)).child(format))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(page(&writing.editor, px(32.), px(8.), cx).overflow_y_scroll().track_scroll(&writing.scroll).pb(px(32.))),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(71.))
                    .mx(px(24.))
                    .border_t_1()
                    .border_color(p.border)
                    .h_flex()
                    .items_center()
                    .gap(px(9.))
                    .child(icon(glyph, 20, color))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).line_height(px(20.)).text_color(color).child(state))
                    .child(
                        bar::confirm("writing-done", t("desktop.canvas.photo.done"), false, p)
                            .h(px(36.))
                            .px(px(24.))
                            .on_click(cx.listener(|this, _, window, cx| this.end_writing(window, cx))),
                    ),
            );
        let target = cx.entity().downgrade();
        Some(dialog::modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |this, cx| {
                if this.inspector.menu.is_none() {
                    this.end_writing(window, cx);
                }
            });
        }))
    }

    // ---------- 继续创作 ----------

    fn make_category(&self, node: &Value) -> (&'static str, &'static str) {
        let wanted = self.inspector.make.category.or_else(|| node["category"].as_str()).unwrap_or_default();
        MAKES.into_iter().find(|(category, _)| *category == wanted).unwrap_or(MAKES[0])
    }

    /// 选中有内容的文本节点时，卡片下方的继续创作、保存为预设与下载
    pub(in crate::canvas) fn make_bar(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.owner() || self.read_only || self.panel.is_some() || self.inspector.inline.is_some() {
            return None;
        }
        let (node, card) = self.single_card()?;
        let id = string(&node["key"]);
        if media(node) != "text" || self.renaming_node(node) || self.in_run(id) || self.working(id) || card.w < 52. {
            return None;
        }
        let edit = self.inspector.active.as_ref().filter(|edit| edit.matches(node))?;
        if string(&edit.value["text"]).trim().is_empty() {
            return None;
        }
        let p = cx.theme();
        let make = &self.inspector.make;
        let category = self.make_category(node).0;
        let label = t(&format!("desktop.canvas.writing.continue.{category}"));
        let save = t("desktop.canvas.writing.savePreset");
        let measure = |text: &str| {
            let run = window.text_style().to_run(text.len());
            f32::from(window.text_system().layout_line(text.to_owned(), px(14.), &[run], None).width).ceil()
        };
        let w = measure(&label) + 64. + measure(&save) + 46. + 32. + 29.;
        let open = self.inspector.menu.as_ref().is_some_and(|(at, _, _)| *at == make.anchor.get());
        let view = bar::bar("text-make", p)
            .child(
                div()
                    .id("text-continue")
                    .relative()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .h(px(32.))
                    .px(px(8.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .text_color(p.accent)
                    .when(open, |d| d.bg(p.surface_hover))
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .child(make.anchor.track())
                    .child(icon("feather", 20, p.accent))
                    .child(div().flex_none().t_body().child(label))
                    .child(icon(if open { "chevron-up" } else { "chevron-down" }, 16, p.accent))
                    .on_click(cx.listener(move |this, _, window, cx| this.make_menu(category, window, cx))),
            )
            .child(bar::rule(p))
            .child(
                bar::press("text-preset", "note-add", save, true, p)
                    .on_click(cx.listener(|this, _, window, cx| this.save_text_preset(window, cx))),
            )
            .child(
                bar::glyph("text-download", "download", t("common.download"), false, true, p)
                    .on_click(cx.listener(|this, _, _, cx| this.download_text(cx))),
            )
            .into_any_element();
        let area = self.overlay_area();
        let x = between(card.x + (card.w - w) / 2., area.x, area.x + area.w - w);
        let y = between(card.y + card.h + BELOW, area.y, area.y + area.h - bar::BAR);
        Some(rise(SharedString::from(format!("text-make-{id}")), x, y, -8., view, cx))
    }

    fn make_menu(&mut self, current: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.inspector.make.anchor.get();
        let entries = MAKES.map(|(category, glyph)| {
            let target = cx.entity().downgrade();
            menu::Entry::Item(
                menu::Item::new(t(&format!("desktop.canvas.writing.make.{category}")), move |_, cx| {
                    let _ = target.update(cx, |this, cx| this.make_from_text(category, cx));
                })
                .icon(glyph)
                .checked(category == current),
            )
        });
        let menu = cx.new(|_| MenuView::new(entries.to_vec(), 224.));
        self.show_inspector_menu(at, menu, window, cx);
        self.inspector.menu_place = Some(Place::new(Side::Below, Align::Start, 8.).menu());
    }

    /// 以当前文本为来源新建对应分类的图片草稿
    fn make_from_text(&mut self, category: &'static str, cx: &mut Context<Self>) {
        let [id] = self.selected.as_slice() else { return };
        let id = id.clone();
        self.inspector.make.category = Some(category);
        self.flush_inspector(cx);
        self.sources = vec![id];
        self.anchor = None;
        let mut body = self.continuation_draft(&self.sources, "image", Some("prompt"), cx);
        body["category"] = json!(category);
        body["draft"]["prompt"] = json!([t(&format!("desktop.canvas.writing.brief.{category}"))]);
        self.place(body, cx);
    }

    fn download_text(&self, cx: &mut Context<Self>) {
        let Some(edit) = &self.inspector.active else { return };
        let name = string(&edit.value["name"]).trim();
        let name = if name.is_empty() { t("canvas.labels.text") } else { name.to_owned() };
        save_markdown(&name, string(&edit.value["text"]), cx);
    }

    // ---------- 生成中 ----------

    /// 反推、扩写与润色期间的骨架：逐行明暗起伏，下方为往复的进度条与状态
    pub(super) fn writing_pending(&self, label: String, (w, h): (f32, f32), p: Palette, cx: &App) -> AnyElement {
        const ROWS: [f32; 10] = [188., 216., 204., 180., 216., 200., 164., 204., 144., 92.];
        let factor = self.text_scale().min(w / 248.).max(0.05);
        let inner = w - 32. * factor;
        let count = (((h / factor - 76.) / 16.).floor().max(0.) as usize).min(ROWS.len());
        let still = cx.reduce_motion();
        let rows = (0..count).map(|index| {
            let row = div()
                .flex_none()
                .w(px(inner * ROWS[index] / 216.))
                .h(px(8. * factor))
                .mb(px(8. * factor))
                .rounded(px(4. * factor))
                .bg(linear_gradient(90., linear_color_stop(p.background, 0.), linear_color_stop(p.surface_pressed, 1.)));
            if still {
                return row.into_any_element();
            }
            row.with_animation(("writing-row", index), Animation::new(Duration::from_millis(2400)).repeat(), move |row, t| {
                let wave = ((t - index as f32 * 0.06) * std::f32::consts::TAU).cos();
                row.opacity(0.72 + 0.28 * wave)
            })
            .into_any_element()
        });
        let sweep = div().absolute().top_0().h_full().w(relative(0.32)).rounded_full().bg(p.accent);
        let sweep = if still {
            sweep.left_0().into_any_element()
        } else {
            sweep
                .with_animation("writing-sweep", Animation::new(Duration::from_millis(2800)).repeat(), |bar, t| {
                    let wave = (1. - (t * std::f32::consts::TAU).cos()) / 2.;
                    bar.left(relative(0.68 * wave))
                })
                .into_any_element()
        };
        div()
            .size_full()
            .v_flex()
            .p(px(16. * factor))
            .pt(px(20. * factor))
            .child(div().flex_1().min_h_0().overflow_hidden().v_flex().children(rows))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px((4. * factor).max(1.)))
                    .rounded(px(2. * factor))
                    .bg(p.surface_hover)
                    .overflow_hidden()
                    .child(sweep),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(12. * factor))
                    .w_full()
                    .text_center()
                    .truncate()
                    .text_size(px((12. * factor).max(3.)))
                    .line_height(px((16. * factor).max(4.)))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.secondary)
                    .child(label),
            )
            .into_any_element()
    }
}

/// 浮动条从卡片一侧移入并淡入
fn rise(id: impl Into<ElementId>, x: f32, y: f32, from: f32, view: AnyElement, cx: &App) -> AnyElement {
    let holder = div().absolute().left(px(x)).top(px(y)).child(view);
    if cx.reduce_motion() {
        return holder.into_any_element();
    }
    holder
        .with_animation(id, Animation::new(Duration::from_millis(260)), move |holder, t| {
            let t = motion::cubic_out(t);
            holder.opacity(t).top(px(y + from * (1. - t)))
        })
        .into_any_element()
}
