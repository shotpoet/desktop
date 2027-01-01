//! 剧本文档的富文本编辑器：块级排版、光标与选区、键盘与鼠标、输入法、剪贴板；
//! 平时只读（仍可选中与复制），双击进入编辑，Esc、⌘↩、点击文档之外或失焦结束编辑

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
    time::Duration,
};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::doc::{BOLD, Block, CODE, CellPos, ITALIC, Item, Kind, ListKind, Pos, STRIKE};
use super::model::Model;
use super::{MEDIUM, PageScale};
use crate::theme::{Palette, ThemeExt};
use crate::ui::icon;

mod manuscript;
mod review;

pub(crate) use manuscript::{Look, spoken};

/// 编辑器向外发出的事件
pub enum EditorEvent {
    /// 结束编辑：Esc、⌘↩、点击文档之外或失焦
    Finish,
    /// 内容或选区变化，格式工具栏与「问 Agent」据此刷新
    Changed,
    Issue(super::review::Issue, Bounds<Pixels>),
    SceneShot(String),
}

impl EventEmitter<EditorEvent> for Editor {}

const MONO: &str = "Menlo";

actions!(script_editor, [Indent, Outdent]);

/// 注册编辑器专用的快捷键：Tab 与 Shift-Tab 在列表里缩进、在表格里换格，不让它们走全局的焦点切换
pub fn bind_keys(cx: &mut App) {
    static BOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    if BOUND.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }

    cx.bind_keys([KeyBinding::new("tab", Indent, Some("ScriptEditor")), KeyBinding::new("shift-tab", Outdent, Some("ScriptEditor"))]);
}

pub struct Editor {
    pub model: Model,
    pub(super) scale: PageScale,
    look: Look,
    focus: FocusHandle,
    pub editable: bool,
    /// 预览历史版本时只读，不能进入编辑
    pub locked: bool,
    placeholder: String,
    /// 最近一次载入编辑器的 Markdown，与外部内容比较决定要不要换内容
    pub loaded: String,
    /// 进入编辑时导出的 Markdown，结束时与之比较，没有改动就不保存
    pub initial: String,
    layouts: Rc<RefCell<Vec<Option<TextLayout>>>>,
    scroll: ScrollHandle,
    /// 编辑期间点击不算「文档之外」的区域（格式工具栏）
    pub keep: Rc<Cell<Bounds<Pixels>>>,
    caret_on: bool,
    blink: u64,
    dragging: bool,
    marked: Option<Range<usize>>,
    reveal: Rc<Cell<bool>>,
    center: Rc<Cell<bool>>,
    marks: Vec<super::marks::Mark>,
    pub(super) review: Rc<super::review::Scan>,
    pub(super) unsaved: bool,
    /// 文档左上角在窗口里的位置，供外部（「问 Agent」）定位
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    /// 选区在窗口里的包围盒（只读时也有），选中文字后浮出的按钮据此定位
    pub selection_rect: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Editor {
    pub fn new(placeholder: String, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();

        Self {
            model: Model::new(super::doc::Doc::empty()),
            scale: PageScale::NORMAL,
            look: Look::Page,
            focus,
            editable: false,
            locked: false,
            placeholder,
            loaded: String::new(),
            initial: String::new(),
            layouts: Rc::default(),
            scroll,
            keep: Rc::default(),
            caret_on: true,
            blink: 0,
            dragging: false,
            marked: None,
            reveal: Rc::default(),
            center: Rc::default(),
            marks: Vec::new(),
            review: Rc::default(),
            unsaved: false,
            bounds: Rc::default(),
            selection_rect: Rc::default(),
        }
    }

    /// 载入新内容，不进撤销记录
    pub fn load(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.loaded = markdown.to_owned();
        self.model.load(markdown);
        self.unsaved = false;
        self.marks.clear();
        self.center.set(false);
        self.selection_rect.set(None);
        self.marked = None;
        cx.notify();
    }

    pub(super) fn annotate(
        &mut self,
        notes: &[&shotpoet_core::agent::ProjectNote],
        highlight: Option<&str>,
        jump: Option<&super::marks::Jump>,
        cx: &mut Context<Self>,
    ) {
        let (marks, target) = super::marks::locate(&self.model.doc, notes, highlight, jump);
        if let Some(at) = target {
            self.model.set_caret(at);
            self.selection_rect.set(None);
            self.center.set(true);
        }
        if self.marks != marks || target.is_some() {
            self.marks = marks;
            cx.notify();
        }
    }

    pub fn markdown(&self) -> String {
        self.model.doc.to_markdown().trim().to_owned()
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// 进入编辑，光标落在 `at`
    pub fn start(&mut self, at: Option<Pos>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.unsaved {
            self.initial = self.markdown();
        }
        self.editable = true;

        if let Some(at) = at {
            self.model.set_caret(at);
        } else {
            let last = self.model.doc.blocks.len() - 1;
            let off = self.model.doc.blocks[last].len();
            self.model.set_caret(Pos { block: last, off });
        }

        window.focus(&self.focus, cx);
        self.touch(cx);
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.editable = false;
        self.marked = None;
        self.model.pending = None;
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    pub fn changed(&self) -> bool {
        self.markdown() != self.initial
    }

    /// 操作之后：光标常亮并重新计时闪烁，滚到光标处
    fn touch(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        self.blink += 1;
        self.reveal.set(true);
        let id = self.blink;

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;

                let alive = this.update(cx, |this, cx| {
                    if this.blink != id {
                        return false;
                    }
                    if this.editable {
                        this.caret_on = !this.caret_on;
                        cx.notify();
                    }
                    true
                });

                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.touch(cx);
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    // ---------- 命中测试 ----------

    fn byte_to_char(block: &Block, byte: usize) -> usize {
        let mut count = 0;
        let mut at = 0;

        for ch in &block.text {
            if at >= byte {
                break;
            }
            at += ch.c.len_utf8();
            count += 1;
        }

        count
    }

    fn char_to_byte(block: &Block, off: usize) -> usize {
        block.text[..off.min(block.len())].iter().map(|ch| ch.c.len_utf8()).sum()
    }

    fn pos_in(&self, index: usize, layout: &TextLayout, point: Point<Pixels>) -> Pos {
        let block = &self.model.doc.blocks[index];
        let byte = match layout.index_for_position(point) {
            Ok(byte) | Err(byte) => byte,
        };

        Pos { block: index, off: Self::byte_to_char(block, byte).min(block.len()) }
    }

    /// 窗口里的一点对应的文档位置：点在某个块的文字范围内取那一块，否则取离它最近的块
    fn pos_for_point(&self, point: Point<Pixels>) -> Option<Pos> {
        let layouts = self.layouts.borrow();
        let mut best: Option<(usize, f32, f32)> = None;

        for (index, layout) in layouts.iter().enumerate() {
            let Some(layout) = layout else { continue };
            let bounds = layout.bounds();

            if bounds.contains(&point) {
                return Some(self.pos_in(index, layout, point));
            }

            let dy = if point.y < bounds.top() {
                bounds.top() - point.y
            } else if point.y > bounds.bottom() {
                point.y - bounds.bottom()
            } else {
                px(0.)
            };
            let dx = if point.x < bounds.left() {
                bounds.left() - point.x
            } else if point.x > bounds.right() {
                point.x - bounds.right()
            } else {
                px(0.)
            };
            let (dy, dx): (f32, f32) = (dy.into(), dx.into());

            if best.is_none_or(|(_, by, bx)| dy < by || (dy == by && dx < bx)) {
                best = Some((index, dy, dx));
            }
        }

        let (index, _, _) = best?;
        let layout = layouts[index].as_ref()?;

        Some(self.pos_in(index, layout, point))
    }

    fn caret_point(&self, pos: Pos) -> Option<(Point<Pixels>, Pixels)> {
        let layouts = self.layouts.borrow();
        let layout = layouts.get(pos.block)?.as_ref()?;
        let byte = Self::char_to_byte(&self.model.doc.blocks[pos.block], pos.off);
        let line = layout.line_height();
        let point = layout.position_for_index(byte).unwrap_or(layout.bounds().origin);

        Some((point, line))
    }

    // ---------- 鼠标 ----------

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.pos_for_point(event.position) else { return };

        if !self.editable {
            if event.click_count >= 2 && !self.locked {
                self.start(Some(pos), window, cx);
                return;
            }

            self.model.set_caret(pos);
            self.dragging = true;
            window.focus(&self.focus, cx);
            cx.emit(EditorEvent::Changed);
            cx.notify();
            return;
        }

        window.focus(&self.focus, cx);

        match event.click_count {
            1 => {
                if event.modifiers.shift {
                    let anchor = self.model.anchor;
                    self.model.set_selection(anchor, pos);
                } else {
                    self.model.set_caret(pos);
                }
                self.dragging = true;
            }
            2 => {
                let (a, b) = self.model.word_range(pos);
                self.model.set_selection(a, b);
                self.dragging = true;
            }
            _ => {
                let len = self.model.doc.blocks[pos.block].len();
                self.model.set_selection(Pos { block: pos.block, off: 0 }, Pos { block: pos.block, off: len });
            }
        }

        self.marked = None;
        self.edited(cx);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging || !event.dragging() {
            return;
        }

        if let Some(pos) = self.pos_for_point(event.position) {
            let anchor = self.model.anchor;
            self.model.set_selection(anchor, pos);
            self.reveal.set(true);
            cx.emit(EditorEvent::Changed);
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            cx.emit(EditorEvent::Changed);
        }
    }

    // ---------- 键盘 ----------

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let m = event.keystroke.modifiers;
        let command = m.platform || m.control && !cfg!(target_os = "macos");
        let handled = self.handle_key(key, m.shift, m.alt, command, cx);

        if handled {
            cx.stop_propagation();
        }
    }

    fn move_to(&mut self, pos: Pos, extend: bool, cx: &mut Context<Self>) {
        if extend {
            let anchor = self.model.anchor;
            self.model.set_selection(anchor, pos);
        } else {
            self.model.set_caret(pos);
        }
        self.edited(cx);
    }

    fn adjacent_block(&self, index: usize, down: bool) -> Option<usize> {
        let blocks = &self.model.doc.blocks;

        if let Kind::Cell(cell) = blocks[index].kind {
            let row = if down { cell.row + 1 } else { cell.row.wrapping_sub(1) };

            if let Some(found) =
                blocks.iter().position(|b| matches!(b.kind, Kind::Cell(c) if c.table == cell.table && c.row == row && c.col == cell.col))
            {
                return Some(found);
            }

            let mut at = index;
            while down && at + 1 < blocks.len() && matches!(blocks[at + 1].kind, Kind::Cell(c) if c.table == cell.table) {
                at += 1;
            }
            while !down && at > 0 && matches!(blocks[at - 1].kind, Kind::Cell(c) if c.table == cell.table) {
                at -= 1;
            }

            return if down { (at + 1 < blocks.len()).then_some(at + 1) } else { at.checked_sub(1) };
        }

        let next = if down { index + 1 } else { index.checked_sub(1)? };
        let target = blocks.get(next)?;

        if let Kind::Cell(cell) = target.kind {
            // 从表格外进入：向下进第一行的第一格，向上进最后一行的第一格
            let rows = blocks
                .iter()
                .filter_map(|b| match b.kind {
                    Kind::Cell(c) if c.table == cell.table => Some(c.row),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let row = if down { 0 } else { rows };

            return blocks.iter().position(|b| matches!(b.kind, Kind::Cell(c) if c.table == cell.table && c.row == row && c.col == 0));
        }

        Some(next)
    }

    fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let head = self.model.head;
        let Some((point, line)) = self.caret_point(head) else { return };
        let probe = Point { x: point.x, y: if down { point.y + line * 1.5 } else { point.y - line * 0.5 } };

        let inside =
            self.layouts.borrow().get(head.block).and_then(|l| l.as_ref().map(TextLayout::bounds)).is_some_and(|b| b.contains(&probe));

        let target = if inside {
            let layouts = self.layouts.borrow();
            layouts[head.block].as_ref().map(|layout| self.pos_in(head.block, layout, probe))
        } else {
            self.adjacent_block(head.block, down).map(|index| {
                let layouts = self.layouts.borrow();

                match layouts.get(index).and_then(|l| l.as_ref()) {
                    Some(layout) => {
                        let bounds = layout.bounds();
                        let line = layout.line_height();
                        let y = if down { bounds.top() + line * 0.5 } else { bounds.bottom() - line * 0.5 };
                        self.pos_in(index, layout, Point { x: point.x, y })
                    }
                    None => Pos { block: index, off: 0 },
                }
            })
        };

        let target = target.unwrap_or(if down {
            let last = self.model.doc.blocks.len() - 1;
            Pos { block: last, off: self.model.doc.blocks[last].len() }
        } else {
            Pos::default()
        });

        self.move_to(target, extend, cx);
    }

    fn handle_key(&mut self, key: &str, shift: bool, alt: bool, command: bool, cx: &mut Context<Self>) -> bool {
        if self.marked.is_some() && !matches!(key, "left" | "right" | "up" | "down") && !command {
            return false;
        }

        if command {
            match key {
                "a" => {
                    self.model.select_all();
                    self.edited(cx);
                    return true;
                }
                "c" => {
                    self.copy(cx);
                    return true;
                }
                _ => {}
            }
        }

        if !self.editable {
            return match key {
                "escape" => {
                    let head = self.model.head;
                    self.model.set_caret(head);
                    self.edited(cx);
                    true
                }
                _ => false,
            };
        }

        if command {
            match key {
                "enter" => {
                    cx.emit(EditorEvent::Finish);
                    return true;
                }
                "x" if !shift => {
                    self.copy(cx);
                    self.model.checkpoint(super::model::Step::Other);
                    self.model.delete_selection();
                    self.edited(cx);
                    return true;
                }
                "v" => {
                    self.paste(cx);
                    return true;
                }
                "z" => {
                    if shift {
                        self.model.redo()
                    } else {
                        self.model.undo()
                    };
                    self.marked = None;
                    self.edited(cx);
                    return true;
                }
                "y" if !cfg!(target_os = "macos") => {
                    self.model.redo();
                    self.edited(cx);
                    return true;
                }
                "b" if !shift && !alt => return self.format(|m| m.toggle_mark(BOLD), cx),
                "i" if !shift && !alt => return self.format(|m| m.toggle_mark(ITALIC), cx),
                "1" | "2" | "3" if alt => {
                    let level = key.parse::<u8>().unwrap_or(1);
                    return self.format(move |m| m.toggle_heading(level), cx);
                }
                "b" if shift => return self.format(|m| m.toggle_quote(), cx),
                _ if self.look != Look::Page => {}
                "e" if !shift && !alt => return self.format(|m| m.toggle_mark(CODE), cx),
                "s" if shift => return self.format(|m| m.toggle_mark(STRIKE), cx),
                "x" if shift => return self.format(|m| m.toggle_mark(STRIKE), cx),
                "8" if shift => return self.format(|m| m.toggle_list(false), cx),
                "7" if shift => return self.format(|m| m.toggle_list(true), cx),
                _ => {}
            }
        }

        let word = alt;

        match key {
            "escape" => {
                cx.emit(EditorEvent::Finish);
                true
            }
            "enter" => {
                if shift {
                    self.model.shift_enter()
                } else {
                    self.model.enter()
                }
                self.edited(cx);
                true
            }
            "backspace" => {
                if self.model.collapsed() && (word || command) {
                    let head = self.model.head;
                    let target = if command { Pos { block: head.block, off: 0 } } else { self.model.word_step(head, false) };

                    if target != head {
                        self.model.checkpoint(super::model::Step::Other);
                        let caret = self.model.delete_range(target, head);
                        self.model.set_caret(caret);
                        self.edited(cx);
                        return true;
                    }
                }
                self.model.backspace();
                self.edited(cx);
                true
            }
            "delete" => {
                if self.model.collapsed() && (word || command) {
                    let head = self.model.head;
                    let target = if command {
                        Pos { block: head.block, off: self.model.doc.blocks[head.block].len() }
                    } else {
                        self.model.word_step(head, true)
                    };

                    if target != head {
                        self.model.checkpoint(super::model::Step::Other);
                        let caret = self.model.delete_range(head, target);
                        self.model.set_caret(caret);
                        self.edited(cx);
                        return true;
                    }
                }
                self.model.delete_forward();
                self.edited(cx);
                true
            }
            "left" | "right" => {
                let forward = key == "right";
                let head = self.model.head;

                let target = if command {
                    let len = self.model.doc.blocks[head.block].len();
                    Pos { block: head.block, off: if forward { len } else { 0 } }
                } else if word {
                    self.model.word_step(head, forward)
                } else if !shift && !self.model.collapsed() {
                    let (a, b) = self.model.ordered();
                    if forward { b } else { a }
                } else {
                    self.model.step(head, forward)
                };

                self.move_to(target, shift, cx);
                true
            }
            "up" | "down" => {
                if command {
                    let down = key == "down";
                    let last = self.model.doc.blocks.len() - 1;
                    let target = if down { Pos { block: last, off: self.model.doc.blocks[last].len() } } else { Pos::default() };
                    self.move_to(target, shift, cx);
                } else {
                    self.vertical(key == "down", shift, cx);
                }
                true
            }
            "home" | "end" => {
                let head = self.model.head;
                let len = self.model.doc.blocks[head.block].len();
                self.move_to(Pos { block: head.block, off: if key == "end" { len } else { 0 } }, shift, cx);
                true
            }
            _ => false,
        }
    }

    fn format(&mut self, action: impl FnOnce(&mut Model), cx: &mut Context<Self>) -> bool {
        action(&mut self.model);
        self.edited(cx);
        true
    }

    /// 工具栏与快捷键共用：对模型做一次格式修改
    pub fn apply(&mut self, action: impl FnOnce(&mut Model), cx: &mut Context<Self>) {
        action(&mut self.model);
        self.edited(cx);
    }

    // ---------- 剪贴板 ----------

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.model.collapsed() {
            return;
        }

        let text = self.model.selected_text();
        let markdown = self.model.selected_markdown();
        let item = ClipboardItem::new_string_with_json_metadata(text, markdown);

        cx.write_to_clipboard(item);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let Some(text) = item.text() else { return };

        // 来自本编辑器的复制带着 Markdown；其余的纯文本里有 Markdown 写法时按 Markdown 解析
        let own: Option<String> = item.metadata().and_then(|meta| serde_json::from_str::<String>(meta).ok());

        match own {
            own if self.look != Look::Page => self.model.insert_lines(&own.unwrap_or(text)),
            Some(markdown) if self.same_text(&markdown, &text) => self.model.insert_markdown(&markdown),
            _ if looks_like_markdown(&text) && !matches!(self.model.doc.blocks[self.model.head.block].kind, Kind::Code(_)) => {
                self.model.insert_markdown(&text)
            }
            _ => self.model.insert_plain(&text),
        }

        self.edited(cx);
    }

    fn same_text(&self, markdown: &str, text: &str) -> bool {
        !markdown.is_empty() && !text.is_empty()
    }

    // ---------- 渲染 ----------

    fn gap(previous: &Block, block: &Block) -> f32 {
        match (previous.item, block.item) {
            (Some(before), Some(now)) => {
                if !now.marker {
                    6.
                } else if now.depth > before.depth {
                    0.
                } else {
                    4.
                }
            }
            _ => match block.kind {
                Kind::Heading(2) => 24.,
                Kind::Heading(level) if level >= 3 => 16.,
                _ => 8.,
            },
        }
    }

    /// 一个块的文字与样式：段内的样式、选区与链接
    fn runs(&self, block: &Block, index: usize, base: &TextStyleBase, window: &Window, p: &Palette) -> (SharedString, Vec<TextRun>) {
        let default_font = window.text_style().font();
        let selection = if self.model.collapsed() {
            None
        } else {
            let (a, b) = self.model.ordered();
            (a.block <= index && index <= b.block).then(|| {
                let from = if index == a.block { a.off } else { 0 };
                let to = if index == b.block { b.off } else { block.len() };
                from..to
            })
        };

        let accent: Hsla = Hsla::from(p.accent).opacity(0.25);
        let code_background: Hsla = p.alpha1.into();
        let mut text = String::new();
        let mut runs: Vec<TextRun> = Vec::new();

        for (at, ch) in block.text.iter().enumerate() {
            let selected = selection.as_ref().is_some_and(|range| range.contains(&at));
            let mark = self.marks.iter().find(|mark| mark.range.contains(&Pos { block: index, off: at }));
            let mut font = default_font.clone();
            font.weight = if ch.s.marks & BOLD != 0 { FontWeight(base.weight.0.max(600.)) } else { base.weight };

            if ch.s.marks & ITALIC != 0 {
                font.style = FontStyle::Italic;
            }
            if base.mono || ch.s.marks & CODE != 0 {
                font.family = MONO.into();
            } else if base.serif {
                font.family = crate::theme::SERIF.into();
            }

            let run = TextRun {
                len: ch.c.len_utf8(),
                font,
                color: base.color.into(),
                background_color: if selected {
                    Some(accent)
                } else if !self.editable
                    && let Some(mark) = mark
                {
                    Some(Hsla::from(if mark.note { p.warning } else { p.accent }).opacity(0.16))
                } else if ch.s.marks & CODE != 0 && !base.mono {
                    Some(code_background)
                } else {
                    None
                },
                underline: (ch.s.link != 0).then(|| UnderlineStyle {
                    thickness: self.scale.px(1.),
                    color: Some(p.border_strong.into()),
                    wavy: false,
                }),
                strikethrough: (ch.s.marks & STRIKE != 0)
                    .then(|| StrikethroughStyle { thickness: self.scale.px(1.), color: Some(base.color.into()) }),
            };

            text.push(ch.c);

            match runs.last_mut() {
                Some(last) if same_run(last, &run) => last.len += run.len,
                _ => runs.push(run),
            }
        }

        (text.into(), runs)
    }

    fn text_element(&self, index: usize, block: &Block, base: &TextStyleBase, window: &Window, p: &Palette) -> AnyElement {
        let placeholder = self.model.doc.blocks.len() == 1
            && block.is_empty()
            && matches!(block.kind, Kind::Paragraph)
            && block.item.is_none()
            && !block.quote;

        let styled = if placeholder {
            let color = match (self.look, self.editable) {
                (Look::Page, true) => p.disabled,
                (Look::Page, false) => p.primary,
                _ => p.tertiary,
            };
            let mut font = window.text_style().font();
            font.weight = base.weight;
            let text: SharedString = self.placeholder.clone().into();
            let run = TextRun { len: text.len(), font, color: color.into(), background_color: None, underline: None, strikethrough: None };

            StyledText::new(text).with_runs(vec![run])
        } else {
            let (text, runs) = self.runs(block, index, base, window, p);

            if text.is_empty() { StyledText::new(" ") } else { StyledText::new(text).with_runs(runs) }
        };

        {
            let mut layouts = self.layouts.borrow_mut();
            if layouts.len() <= index {
                layouts.resize(index + 1, None);
            }
            layouts[index] = Some(styled.layout().clone());
        }

        div()
            .w_full()
            .min_h(self.scale.px(base.line))
            .when(placeholder && self.look != Look::Page, |d| d.pl(self.scale.px(manuscript::LEAD)))
            .child(styled)
            .into_any_element()
    }

    fn block_style(&self, block: &Block, p: &Palette) -> TextStyleBase {
        let color = if block.quote { p.secondary } else { p.primary };

        match &block.kind {
            Kind::Heading(1) => TextStyleBase { size: 22., line: 28., weight: MEDIUM, color, mono: false, serif: false },
            Kind::Heading(2) => TextStyleBase { size: 16., line: 24., weight: MEDIUM, color, mono: false, serif: false },
            Kind::Heading(_) => TextStyleBase { size: 14., line: 20., weight: MEDIUM, color, mono: false, serif: false },
            Kind::Code(_) => TextStyleBase { size: 13., line: 20., weight: FontWeight::NORMAL, color: p.primary, mono: true, serif: false },
            Kind::Cell(cell) => TextStyleBase {
                size: 14.,
                line: 20.,
                weight: if cell.header { MEDIUM } else { FontWeight::NORMAL },
                color: p.primary,
                mono: false,
                serif: false,
            },
            _ => {
                let done = matches!(block.item, Some(Item { kind: ListKind::Task(true), .. }));
                TextStyleBase {
                    size: 14.,
                    line: 20.,
                    weight: FontWeight::NORMAL,
                    color: if done { p.tertiary } else { color },
                    mono: false,
                    serif: false,
                }
            }
        }
    }

    fn block_view(&self, index: usize, numbering: &mut Numbering, window: &Window, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let block = &self.model.doc.blocks[index];
        let scale = self.scale;

        if let Kind::Rule = block.kind {
            {
                let mut layouts = self.layouts.borrow_mut();
                if layouts.len() <= index {
                    layouts.resize(index + 1, None);
                }
                layouts[index] = None;
            }

            return div().w_full().h(scale.px(1.)).bg(p.border).into_any_element();
        }

        let base = self.block_style(block, p);
        let text = self.text_element(index, block, &base, window, p);

        let mut content = match &block.kind {
            Kind::Code(_) => div().w_full().p(scale.px(12.)).rounded(scale.px(8.)).bg(p.alpha1).child(text).into_any_element(),
            _ => div().w_full().text_size(scale.px(base.size)).line_height(scale.px(base.line)).child(text).into_any_element(),
        };

        if let Some(item) = block.item {
            let number = numbering.number(item);
            let task_index = index;
            let editable = self.editable;
            let marker_row = base.line;

            let marker = match item.kind {
                ListKind::Bullet if item.marker => div()
                    .absolute()
                    .left(scale.px(-12.5))
                    .top(scale.px((marker_row - 5.) / 2.))
                    .size(scale.px(5.))
                    .rounded_full()
                    .bg(p.tertiary)
                    .into_any_element(),
                ListKind::Ordered if item.marker => div()
                    .absolute()
                    .left(scale.px(-22.))
                    .w(scale.px(20.))
                    .h(scale.px(marker_row))
                    .flex()
                    .justify_end()
                    .text_color(p.tertiary)
                    .child(format!("{number}."))
                    .into_any_element(),
                ListKind::Task(done) if item.marker => div()
                    .id(("task", task_index))
                    .absolute()
                    .left(scale.px(-22.))
                    .h(scale.px(marker_row))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .size(scale.px(14.))
                            .rounded(scale.px(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(if done { p.accent } else { p.border_strong })
                            .bg(if done { p.accent } else { p.surface })
                            .when(done, |el| el.child(icon("check", 12, p.inverse).size(scale.px(12.)))),
                    )
                    .when(editable, |el| {
                        el.cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.model.toggle_task(task_index);
                                this.edited(cx);
                                cx.stop_propagation();
                            }),
                        )
                    })
                    .into_any_element(),
                _ => div().into_any_element(),
            };

            let indent = match item.kind {
                ListKind::Task(_) => 22. + 20. * item.depth as f32,
                _ => 20. * (item.depth as f32 + 1.),
            };

            content = div()
                .relative()
                .w_full()
                .pl(scale.px(indent))
                .child(div().absolute().left(scale.px(indent)).top(px(0.)).size(px(0.)).child(marker))
                .child(content)
                .into_any_element();
        }

        if block.quote {
            content = div().w_full().pl(scale.px(12.)).border_l(scale.px(2.)).border_color(p.border).child(content).into_any_element();
        }

        content
    }

    /// 一张表格：通栏，1px 描边，单元格内边距 6 x 8，表头为中等字重与浅底
    fn table_view(&self, range: Range<usize>, window: &Window, p: &Palette) -> AnyElement {
        let scale = self.scale;
        let blocks = &self.model.doc.blocks;
        let Kind::Cell(first) = blocks[range.start].kind else { return div().into_any_element() };
        let rows = range
            .clone()
            .filter_map(|i| match blocks[i].kind {
                Kind::Cell(c) => Some(c.row),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1;
        let columns = range
            .clone()
            .filter_map(|i| match blocks[i].kind {
                Kind::Cell(c) => Some(c.col),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1;
        let _ = first;

        // 列宽按各列最长内容的宽度（中文按两倍）比例分配
        let weights: Vec<f32> = (0..columns)
            .map(|col| {
                range
                    .clone()
                    .filter(|i| matches!(blocks[*i].kind, Kind::Cell(c) if c.col == col))
                    .map(|i| blocks[i].text.iter().map(|ch| if ch.c.is_ascii() { 1.0 } else { 2.0 }).sum::<f32>())
                    .fold(0., f32::max)
                    .max(3.)
            })
            .collect();

        let mut table = div().w_full().v_flex().border_t_1().border_l_1().border_color(p.border);

        for row in 0..rows {
            let mut line = div().w_full().h_flex().items_stretch();

            for col in 0..columns {
                let found =
                    range.clone().find(|i| matches!(blocks[*i].kind, Kind::Cell(CellPos { row: r, col: c, .. }) if r == row && c == col));
                let mut cell = div()
                    .flex_basis(scale.px(weights[col as usize] * 7. + 16.))
                    .flex_grow(weights[col as usize])
                    .flex_shrink(1.)
                    .min_w_0()
                    .px(scale.px(8.))
                    .py(scale.px(6.))
                    .border_r_1()
                    .border_b_1()
                    .border_color(p.border);

                if let Some(index) = found {
                    let block = &blocks[index];
                    let header = matches!(block.kind, Kind::Cell(c) if c.header);
                    let base = self.block_style(block, p);
                    let text = self.text_element(index, block, &base, window, p);

                    cell = cell
                        .when(header, |el| el.bg(p.alpha1))
                        .child(div().w_full().text_size(scale.px(base.size)).line_height(scale.px(base.line)).child(text));
                }

                line = line.child(cell);
            }

            table = table.child(line);
        }

        table.into_any_element()
    }
}

struct TextStyleBase {
    size: f32,
    line: f32,
    weight: FontWeight,
    color: Rgba,
    mono: bool,
    serif: bool,
}

fn same_run(a: &TextRun, b: &TextRun) -> bool {
    a.font == b.font
        && a.color == b.color
        && a.background_color == b.background_color
        && a.underline == b.underline
        && a.strikethrough == b.strikethrough
}

/// 有序列表的编号：同一层连续的项依次加一，离开列表后重新计数
#[derive(Default)]
struct Numbering {
    counters: Vec<u32>,
}

impl Numbering {
    fn number(&mut self, item: Item) -> u32 {
        let depth = item.depth as usize;
        self.counters.truncate(depth + 1);

        while self.counters.len() <= depth {
            self.counters.push(0);
        }

        if item.kind != ListKind::Ordered {
            self.counters[depth] = 0;
            return 0;
        }

        if item.marker {
            let counter = &mut self.counters[depth];
            *counter = if *counter == 0 { item.start.max(1) } else { *counter + 1 };
            return *counter;
        }

        self.counters[depth]
    }

    fn reset(&mut self) {
        self.counters.clear();
    }
}

/// 纯文本里有标题、列表、引用、代码块、表格这类行首写法，或加粗、链接这类行内写法时视为 Markdown
fn looks_like_markdown(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();

        indent <= 3
            && (trimmed.starts_with("# ")
                || trimmed.starts_with("## ")
                || trimmed.starts_with("### ")
                || trimmed.starts_with("#### ")
                || trimmed.starts_with("- ")
                || trimmed.starts_with("* ")
                || trimmed.starts_with("+ ")
                || trimmed.starts_with('>')
                || trimmed.starts_with("```")
                || (digits > 0 && trimmed[digits..].starts_with(". "))
                || (trimmed.starts_with('|') && trimmed[1..].contains('|')))
    }) || (text.contains("**") && text.split("**").count() >= 3)
        || (text.contains("](") && text.contains('['))
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let scale = self.scale;
        let count = self.model.doc.blocks.len();

        {
            let mut layouts = self.layouts.borrow_mut();
            layouts.clear();
            layouts.resize(count, None);
        }

        let mut column = div().v_flex().w_full();
        let mut index = 0;
        let mut numbering = Numbering::default();
        let mut previous: Option<usize> = None;

        while index < count {
            let block = &self.model.doc.blocks[index];
            if self.look != Look::Page {
                column = column.child(self.line_view(index, window, &p));
                index += 1;
                continue;
            }
            let (unit, next) = if let Kind::Cell(cell) = block.kind {
                let mut end = index;
                while end < count && matches!(self.model.doc.blocks[end].kind, Kind::Cell(c) if c.table == cell.table) {
                    end += 1;
                }
                numbering.reset();
                (self.table_view(index..end, window, &p), end)
            } else {
                if block.item.is_none() {
                    numbering.reset();
                }
                (self.block_view(index, &mut numbering, window, &p, cx), index + 1)
            };

            let gap = scale.px(previous.map_or(0., |before| Self::gap(&self.model.doc.blocks[before], block)));
            if self.editable {
                column = column.child(div().w_full().mt(gap).child(unit));
            } else {
                column = column.children(self.deletions(index, p)).child(self.review_block(index, unit, p, cx).mt(gap));
            }
            previous = Some(next - 1);
            index = next;
        }
        if !self.editable {
            column = column.children(self.deletions(count, p));
        }

        let entity = cx.entity();
        let notify = entity.clone();
        let layouts = self.layouts.clone();
        let doc_bounds = self.bounds.clone();
        let selection_rect = self.selection_rect.clone();
        let scroll = self.scroll.clone();
        let reveal = self.reveal.clone();
        let center = self.center.clone();
        let head = self.model.head;
        let (first, last) = self.model.ordered();
        let collapsed = self.model.collapsed();
        let caret_on = self.editable && self.caret_on && collapsed;
        let editable = self.editable;
        let focus = self.focus.clone();
        let lined = self.look != Look::Page;
        let caret_color: Hsla = if lined { p.accent } else { p.primary }.into();
        let caret_width = if lined { px(2.) } else { scale.px(1.5) };
        let lead = if lined && count == 1 && self.model.doc.blocks[0].is_empty() && matches!(self.model.doc.blocks[0].kind, Kind::Paragraph)
        {
            scale.px(manuscript::LEAD)
        } else {
            px(0.)
        };
        let head_byte = Self::char_to_byte(&self.model.doc.blocks[head.block.min(count - 1)], head.off);
        let first_byte = Self::char_to_byte(&self.model.doc.blocks[first.block.min(count - 1)], first.off);
        let last_byte = Self::char_to_byte(&self.model.doc.blocks[last.block.min(count - 1)], last.off);
        let editing_top = px(if lined { 8. } else { 64. });

        let overlay = canvas(
            move |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                doc_bounds.set(bounds);
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);

                let layouts = layouts.borrow();
                let rect_of = |block: usize, byte: usize| -> Option<(Point<Pixels>, Pixels)> {
                    let layout = layouts.get(block)?.as_ref()?;
                    Some((layout.position_for_index(byte).unwrap_or(layout.bounds().origin), layout.line_height()))
                };

                if let Some((point, line)) = rect_of(head.block, head_byte) {
                    if caret_on {
                        let origin = Point { x: point.x - lead, y: point.y };
                        window.paint_quad(fill(Bounds { origin, size: size(caret_width, line) }, caret_color));
                    }

                    let locate = center.replace(false);
                    if locate || editable && reveal.replace(false) {
                        let view = scroll.bounds();
                        let mut offset = scroll.offset();

                        if locate {
                            offset.y = (offset.y + view.center().y - point.y - line / 2.).min(px(0.));
                        } else if point.y + line > view.bottom() - px(24.) {
                            offset.y -= point.y + line - (view.bottom() - px(24.));
                        } else if point.y < view.top() + editing_top {
                            offset.y += view.top() + editing_top - point.y;
                        }

                        if offset != scroll.offset() {
                            scroll.set_offset(offset);
                            window.refresh();
                        }
                    }
                }

                if collapsed {
                    selection_rect.set(None);
                } else if let (Some((a, first_line)), Some((b, last_line))) =
                    (rect_of(first.block, first_byte), rect_of(last.block, last_byte))
                {
                    let top = a.y.min(b.y);
                    let bottom = (a.y + first_line).max(b.y + last_line);
                    let (left, right) =
                        if first.block == last.block { (a.x.min(b.x), a.x.max(b.x)) } else { (bounds.left(), bounds.right()) };

                    let next = Bounds::from_corners(point(left, top), point(right, bottom));

                    if selection_rect.replace(Some(next)) != Some(next) {
                        notify.update(cx, |_, cx| cx.emit(EditorEvent::Changed));
                    }
                }
            },
        )
        .absolute()
        .size_full();

        let editable = self.editable;

        let editor = div()
            .id("script-editor")
            .key_context("ScriptEditor")
            .track_focus(&self.focus)
            .relative()
            .w_full()
            .text_color(p.primary)
            .text_size(scale.px(14.))
            .line_height(scale.px(20.))
            .when(editable, |el| el.cursor_text())
            .on_key_down(cx.listener(Self::key_down));

        #[cfg(target_os = "macos")]
        let editor = {
            use gpui_kit::base::input;

            editor
                .on_action(cx.listener(|this, _: &input::SelectAll, _, cx| this.apply(Model::select_all, cx)))
                .when(!self.model.collapsed(), |editor| editor.on_action(cx.listener(|this, _: &input::Copy, _, cx| this.copy(cx))))
                .when(editable && !self.model.collapsed(), |editor| {
                    editor.on_action(cx.listener(|this, _: &input::Cut, _, cx| {
                        this.handle_key("x", false, false, true, cx);
                    }))
                })
                .when(editable, |editor| editor.on_action(cx.listener(|this, _: &input::Paste, _, cx| this.paste(cx))))
                .when(editable && self.model.can_undo(), |editor| {
                    editor.on_action(cx.listener(|this, _: &input::Undo, _, cx| {
                        this.handle_key("z", false, false, true, cx);
                    }))
                })
                .when(editable && self.model.can_redo(), |editor| {
                    editor.on_action(cx.listener(|this, _: &input::Redo, _, cx| {
                        this.handle_key("z", true, false, true, cx);
                    }))
                })
        };

        editor
            .on_action(cx.listener(|this, _: &Indent, _, cx| {
                if this.editable {
                    this.model.tab(false);
                    this.edited(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Outdent, _, cx| {
                if this.editable {
                    this.model.tab(true);
                    this.edited(cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if this.look != Look::Page || this.keep.get().contains(&event.position) {
                    // 工具栏与「问 Agent」按钮上的点击不算文档之外
                } else if this.editable {
                    cx.emit(EditorEvent::Finish);
                } else if !this.model.collapsed() {
                    let head = this.model.head;
                    this.model.set_caret(head);
                    cx.emit(EditorEvent::Changed);
                    cx.notify();
                }
            }))
            .child(column)
            .child(overlay)
    }
}

// ---------- 输入法与文本输入 ----------

impl Editor {
    /// 把输入法给出的范围设为选区；与现有选区相同时保持原样，避免清掉待用的样式
    fn select_utf16(&mut self, range: &Range<usize>) {
        let (a, b) = (self.model.pos_at_utf16(range.start), self.model.pos_at_utf16(range.end));

        if (a, b) != self.model.ordered() {
            self.model.set_selection(a, b);
        }
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let flat: Vec<u16> = self.model.flat().encode_utf16().collect();
        let end = range.end.min(flat.len());
        let start = range.start.min(end);

        *adjusted = Some(start..end);

        Some(String::from_utf16_lossy(&flat[start..end]))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let (a, b) = self.model.ordered();

        Some(UTF16Selection { range: self.model.to_utf16(a)..self.model.to_utf16(b), reversed: self.model.head < self.model.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone()
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }

        if let Some(range) = range.or_else(|| self.marked.clone()) {
            self.select_utf16(&range);
        }

        self.marked = None;
        self.model.insert_text(text);
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable {
            return;
        }

        if let Some(range) = range.or_else(|| self.marked.clone()) {
            self.select_utf16(&range);
        }

        let start = self.model.to_utf16(self.model.ordered().0);
        self.model.insert_text(text);
        let length: usize = text.encode_utf16().count();

        self.marked = if text.is_empty() { None } else { Some(start..start + length) };

        if let Some(selected) = selected {
            let a = self.model.pos_at_utf16(start + selected.start);
            let b = self.model.pos_at_utf16(start + selected.end);
            self.model.set_selection(a, b);
        }

        self.edited(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let pos = self.model.pos_at_utf16(range.start);
        let (point, line) = self.caret_point(pos)?;

        Some(Bounds { origin: point, size: size(self.scale.px(1.), line) })
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let pos = self.pos_for_point(point)?;

        Some(self.model.to_utf16(pos))
    }
}
