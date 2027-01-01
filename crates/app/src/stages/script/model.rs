//! 编辑模型：文档、选区、撤销记录与所有编辑动作，不依赖界面

use std::time::{Duration, Instant};

use super::doc::{BOLD, Block, CODE, Ch, Doc, ITALIC, Item, Kind, ListKind, Pos, STRIKE, Style};

/// 撤销记录里一步的合并方式：连续的同类输入合成一步
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Typing,
    Deleting,
    Other,
}

#[derive(Clone)]
struct Snapshot {
    blocks: Vec<Block>,
    anchor: Pos,
    head: Pos,
}

pub struct Model {
    pub doc: Doc,
    pub anchor: Pos,
    pub head: Pos,
    /// 光标处下一个输入使用的样式：切换格式但没有选区时记下
    pub pending: Option<u8>,
    /// 一行对应一个块：没有列表、代码块与段内换行
    pub lined: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last: (Step, Instant),
}

const MERGE_WINDOW: Duration = Duration::from_millis(1000);

impl Model {
    pub fn new(doc: Doc) -> Self {
        Self {
            doc,
            anchor: Pos::default(),
            head: Pos::default(),
            pending: None,
            lined: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last: (Step::Other, Instant::now()),
        }
    }

    pub fn load(&mut self, markdown: &str) {
        self.doc = Doc::from_markdown(markdown);
        self.anchor = Pos::default();
        self.head = Pos::default();
        self.pending = None;
        self.undo.clear();
        self.redo.clear();
    }

    // ---------- 选区 ----------

    pub fn ordered(&self) -> (Pos, Pos) {
        if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) }
    }

    pub fn collapsed(&self) -> bool {
        self.anchor == self.head
    }

    pub fn clamp(&self, pos: Pos) -> Pos {
        let block = pos.block.min(self.doc.blocks.len() - 1);
        Pos { block, off: pos.off.min(self.doc.blocks[block].len()) }
    }

    pub fn set_caret(&mut self, pos: Pos) {
        let pos = self.clamp(pos);
        self.anchor = pos;
        self.head = pos;
        self.pending = None;
    }

    pub fn set_selection(&mut self, anchor: Pos, head: Pos) {
        self.anchor = self.clamp(anchor);
        self.head = self.clamp(head);
        self.pending = None;
    }

    pub fn select_all(&mut self) {
        let last = self.doc.blocks.len() - 1;
        self.anchor = Pos::default();
        self.head = Pos { block: last, off: self.doc.blocks[last].len() };
        self.pending = None;
    }

    /// 选区里的纯文本，块之间用换行
    pub fn selected_text(&self) -> String {
        let (a, b) = self.ordered();
        let mut out = String::new();

        for (index, block) in self.doc.blocks.iter().enumerate().take(b.block + 1).skip(a.block) {
            let from = if index == a.block { a.off } else { 0 };
            let to = if index == b.block { b.off } else { block.len() };

            if index > a.block {
                out.push('\n');
            }
            out.push_str(&block.slice(from, to));
        }

        out
    }

    /// 选区的 Markdown：取出选中的部分，保留块与样式
    pub fn selected_markdown(&self) -> String {
        let (a, b) = self.ordered();
        let mut blocks = Vec::new();

        for (index, block) in self.doc.blocks.iter().enumerate().take(b.block + 1).skip(a.block) {
            let mut block = block.clone();
            let from = if index == a.block { a.off } else { 0 };
            let to = if index == b.block { b.off } else { block.len() };

            block.text = block.text[from..to].to_vec();
            blocks.push(block);
        }

        if self.lined { super::lines::lines(&blocks) } else { self.doc.range_markdown(&blocks) }
    }

    // ---------- 撤销 ----------

    fn snapshot(&self) -> Snapshot {
        Snapshot { blocks: self.doc.blocks.clone(), anchor: self.anchor, head: self.head }
    }

    /// 每个修改动作之前调用：`Typing` 与 `Deleting` 在时间窗口内与上一步合并
    pub fn checkpoint(&mut self, step: Step) {
        let now = Instant::now();
        let merge = step != Step::Other && self.last.0 == step && now.duration_since(self.last.1) < MERGE_WINDOW && !self.undo.is_empty();

        if !merge {
            let snapshot = self.snapshot();
            self.undo.push(snapshot);

            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }

        self.redo.clear();
        self.last = (step, now);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.doc.blocks = snapshot.blocks;
        self.anchor = snapshot.anchor;
        self.head = snapshot.head;
        self.pending = None;
        self.last = (Step::Other, Instant::now());
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else { return false };
        self.redo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else { return false };
        self.undo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    // ---------- 删除与输入 ----------

    /// 删除两个位置之间的内容，返回合并后的光标位置；涉及表格单元格时只清空文字，不合并块
    pub fn delete_range(&mut self, a: Pos, b: Pos) -> Pos {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };

        if a == b {
            return a;
        }

        if a.block == b.block {
            self.doc.blocks[a.block].text.drain(a.off..b.off);
            return a;
        }

        let structural = (a.block..=b.block).any(|index| self.doc.blocks[index].is_cell());

        if structural {
            for (index, block) in self.doc.blocks.iter_mut().enumerate().take(b.block + 1).skip(a.block) {
                let from = if index == a.block { a.off } else { 0 };
                let to = if index == b.block { b.off } else { block.len() };
                block.text.drain(from..to);
            }

            // 没有被选到一部分的整行规则线也一并删除
            return a;
        }

        let tail: Vec<Ch> = self.doc.blocks[b.block].text[b.off..].to_vec();
        self.doc.blocks[a.block].text.truncate(a.off);
        self.doc.blocks[a.block].text.extend(tail);
        self.doc.blocks.drain(a.block + 1..=b.block);

        a
    }

    pub fn delete_selection(&mut self) -> bool {
        if self.collapsed() {
            return false;
        }

        let (a, b) = self.ordered();
        let caret = self.delete_range(a, b);
        self.set_caret(caret);
        true
    }

    /// 光标处新输入文字的样式
    fn typing_style(&self, pos: Pos) -> Style {
        let block = &self.doc.blocks[pos.block];

        if matches!(block.kind, Kind::Code(_)) {
            return Style::default();
        }

        let inherited = if pos.off > 0 { block.text[pos.off - 1].s.marks & (BOLD | ITALIC | STRIKE) } else { 0 };

        Style { marks: self.pending.unwrap_or(inherited), link: 0 }
    }

    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }

        self.checkpoint(Step::Typing);
        self.delete_selection();
        self.leave_rule();

        let mut first = true;
        let cell = self.doc.blocks[self.head.block].is_cell();
        let text = if cell { text.replace('\n', " ") } else { text.to_owned() };

        for line in text.split('\n') {
            if !first {
                self.split_at_caret();
            }
            first = false;

            let pos = self.head;
            let style = self.typing_style(pos);
            let chars: Vec<Ch> = line.chars().filter(|c| *c != '\r').map(|c| Ch { c, s: style }).collect();
            let count = chars.len();
            let block = &mut self.doc.blocks[pos.block];

            block.text.splice(pos.off..pos.off, chars);
            self.head.off += count;
            self.anchor = self.head;
        }

        self.pending = None;

        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            self.input_rules(c);
        }
    }

    /// 光标在分割线上时移到下一个段落
    fn leave_rule(&mut self) {
        let index = self.head.block;
        if matches!(self.doc.blocks[index].kind, Kind::Rule) {
            self.doc.blocks.insert(index + 1, Block::paragraph());
            self.set_caret(Pos { block: index + 1, off: 0 });
        }
    }

    /// 在光标处插入画布文本：首行与末行并入光标两侧的文字
    pub fn insert_lines(&mut self, text: &str) {
        self.checkpoint(Step::Other);
        self.delete_selection();
        self.leave_rule();

        let mut incoming = Doc::from_lines(&text.replace("\r\n", "\n").replace('\r', "\n")).blocks.into_iter();
        let Some(first) = incoming.next() else { return };
        let mut at = self.head.block;
        let tail = self.doc.blocks[at].text.split_off(self.head.off);

        if matches!(first.kind, Kind::Paragraph) && !first.quote {
            self.doc.blocks[at].text.extend(first.text);
        } else if self.doc.blocks[at].is_empty() {
            self.doc.blocks[at] = first;
        } else {
            at += 1;
            self.doc.blocks.insert(at, first);
        }
        for block in incoming {
            at += 1;
            self.doc.blocks.insert(at, block);
        }
        if matches!(self.doc.blocks[at].kind, Kind::Rule) {
            at += 1;
            self.doc.blocks.insert(at, Block::paragraph());
        }

        let off = self.doc.blocks[at].len();
        self.doc.blocks[at].text.extend(tail);
        self.set_caret(Pos { block: at, off });
    }

    /// 在光标所在行之后插入分割线，光标移到分割线之后
    pub fn insert_rule(&mut self) {
        self.checkpoint(Step::Other);
        let mut at = self.head.block;

        if self.doc.blocks[at].is_empty() && !matches!(self.doc.blocks[at].kind, Kind::Rule) {
            self.doc.blocks[at] = Block::new(Kind::Rule);
        } else {
            at += 1;
            self.doc.blocks.insert(at, Block::new(Kind::Rule));
        }
        if at + 1 == self.doc.blocks.len() {
            self.doc.blocks.push(Block::paragraph());
        }
        self.set_caret(Pos { block: at + 1, off: 0 });
    }

    /// 把粘贴的纯文本按行拆成块插入
    pub fn insert_plain(&mut self, text: &str) {
        self.checkpoint(Step::Other);
        self.delete_selection();

        let cell = self.doc.blocks[self.head.block].is_cell();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<&str> = text.split('\n').collect();

        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                if cell {
                    self.insert_chars(" ");
                } else {
                    self.split_at_caret();
                }
            }
            self.insert_chars(line);
        }
    }

    fn insert_chars(&mut self, text: &str) {
        let pos = self.head;
        let style = self.typing_style(pos);
        let chars: Vec<Ch> = text.chars().map(|c| Ch { c, s: style }).collect();
        let count = chars.len();

        self.doc.blocks[pos.block].text.splice(pos.off..pos.off, chars);
        self.head.off += count;
        self.anchor = self.head;
    }

    /// 在光标处拆成两个块，后一个块沿用块的类型（标题与代码块除外）
    fn split_at_caret(&mut self) {
        let pos = self.head;
        let block = &mut self.doc.blocks[pos.block];
        let tail = block.text.split_off(pos.off);
        let mut next = block.clone();

        next.text = tail;
        next.kind = match &block.kind {
            Kind::Heading(_) => Kind::Paragraph,
            Kind::Rule => Kind::Paragraph,
            other => other.clone(),
        };

        if let Some(item) = &mut next.item {
            item.marker = true;
            item.start = 1;
            if let ListKind::Task(_) = item.kind {
                item.kind = ListKind::Task(false);
            }
        }

        if matches!(block.kind, Kind::Heading(_)) && pos.off < block.len() + next.text.len() && !next.text.is_empty() {
            next.kind = block.kind.clone();
        }

        self.doc.blocks.insert(pos.block + 1, next);
        self.set_caret(Pos { block: pos.block + 1, off: 0 });
    }

    pub fn shift_enter(&mut self) {
        if self.lined {
            return self.enter();
        }
        self.checkpoint(Step::Other);
        self.delete_selection();
        self.insert_chars("\n");
    }

    pub fn enter(&mut self) {
        self.checkpoint(Step::Other);
        self.delete_selection();

        let pos = self.head;
        let block = self.doc.blocks[pos.block].clone();

        match &block.kind {
            Kind::Cell(cell) => {
                // 移到下一行同一列
                let target = self.doc.blocks.iter().position(
                    |other| matches!(other.kind, Kind::Cell(c) if c.table == cell.table && c.row == cell.row + 1 && c.col == cell.col),
                );
                if let Some(index) = target {
                    self.set_caret(Pos { block: index, off: 0 });
                }
            }
            Kind::Code(_) => {
                let at_end = pos.off == block.len();
                let ends_blank = block.text.ends_with(&[Ch { c: '\n', s: Style::default() }, Ch { c: '\n', s: Style::default() }][..])
                    || (block.len() == 1 && false);

                if at_end && ends_blank {
                    // 连按三次回车离开代码块
                    let length = self.doc.blocks[pos.block].len();
                    self.doc.blocks[pos.block].text.truncate(length - 2);
                    let mut next = Block::paragraph();
                    next.quote = block.quote;
                    self.doc.blocks.insert(pos.block + 1, next);
                    self.set_caret(Pos { block: pos.block + 1, off: 0 });
                } else {
                    self.insert_chars("\n");
                }
            }
            Kind::Rule => {
                self.doc.blocks.insert(pos.block + 1, Block::paragraph());
                self.set_caret(Pos { block: pos.block + 1, off: 0 });
            }
            _ => {
                if block.is_empty() && block.item.is_some() {
                    // 空的列表项：缩进的退一级，顶层的变回段落
                    self.outdent_block(pos.block);
                } else if block.is_empty() && block.quote && block.item.is_none() {
                    self.doc.blocks[pos.block].quote = false;
                } else {
                    let heading = matches!(block.kind, Kind::Heading(_));
                    let at_end = pos.off == block.len();

                    self.split_at_caret();

                    if heading && !at_end {
                        // 标题从中间拆开时两半都是标题，`split_at_caret` 已处理
                    }
                }
            }
        }
    }

    pub fn backspace(&mut self) {
        if !self.collapsed() {
            self.checkpoint(Step::Other);
            self.delete_selection();
            return;
        }

        let pos = self.head;

        if pos.off > 0 {
            self.checkpoint(Step::Deleting);
            self.doc.blocks[pos.block].text.remove(pos.off - 1);
            self.set_caret(Pos { block: pos.block, off: pos.off - 1 });
            return;
        }

        self.checkpoint(Step::Other);
        let block = self.doc.blocks[pos.block].clone();

        if block.is_cell() {
            return;
        }

        if block.item.is_some() {
            self.outdent_block(pos.block);
            return;
        }

        if block.quote {
            self.doc.blocks[pos.block].quote = false;
            return;
        }

        if !matches!(block.kind, Kind::Paragraph) {
            if matches!(block.kind, Kind::Rule) {
                self.doc.blocks.remove(pos.block);
                if self.doc.blocks.is_empty() {
                    self.doc.blocks.push(Block::paragraph());
                }
                let index = pos.block.saturating_sub(1).min(self.doc.blocks.len() - 1);
                let off = self.doc.blocks[index].len();
                self.set_caret(Pos { block: index, off });
            } else {
                self.doc.blocks[pos.block].kind = Kind::Paragraph;
            }
            return;
        }

        if pos.block == 0 {
            return;
        }

        self.merge_into_previous(pos.block);
    }

    fn merge_into_previous(&mut self, index: usize) {
        let previous = index - 1;

        match self.doc.blocks[previous].kind {
            Kind::Rule => {
                self.doc.blocks.remove(previous);
                self.set_caret(Pos { block: previous, off: 0 });
            }
            Kind::Cell(_) => {}
            _ => {
                let text = std::mem::take(&mut self.doc.blocks[index].text);
                let off = self.doc.blocks[previous].len();

                self.doc.blocks[previous].text.extend(text);
                self.doc.blocks.remove(index);
                self.set_caret(Pos { block: previous, off });
            }
        }
    }

    pub fn delete_forward(&mut self) {
        if !self.collapsed() {
            self.checkpoint(Step::Other);
            self.delete_selection();
            return;
        }

        let pos = self.head;
        let block = &self.doc.blocks[pos.block];

        if pos.off < block.len() {
            self.checkpoint(Step::Deleting);
            self.doc.blocks[pos.block].text.remove(pos.off);
            return;
        }

        if pos.block + 1 >= self.doc.blocks.len() || block.is_cell() || self.doc.blocks[pos.block + 1].is_cell() {
            return;
        }

        self.checkpoint(Step::Other);

        if matches!(self.doc.blocks[pos.block + 1].kind, Kind::Rule) {
            self.doc.blocks.remove(pos.block + 1);
        } else {
            let text = std::mem::take(&mut self.doc.blocks[pos.block + 1].text);
            self.doc.blocks[pos.block].text.extend(text);
            self.doc.blocks.remove(pos.block + 1);
        }
    }

    // ---------- 样式 ----------

    /// 选区内是否全部带有这个样式；没有选区时看光标处将要输入的样式
    pub fn mark_active(&self, bit: u8) -> bool {
        if self.collapsed() {
            let pos = self.head;
            return self.typing_style(pos).marks & bit != 0;
        }

        let (a, b) = self.ordered();
        let mut any = false;

        for (index, block) in self.doc.blocks.iter().enumerate().take(b.block + 1).skip(a.block) {
            let from = if index == a.block { a.off } else { 0 };
            let to = if index == b.block { b.off } else { block.len() };

            for ch in &block.text[from..to] {
                any = true;
                if ch.s.marks & bit == 0 {
                    return false;
                }
            }
        }

        any
    }

    pub fn toggle_mark(&mut self, bit: u8) {
        if self.collapsed() {
            let current = self.typing_style(self.head).marks;
            self.pending = Some(current ^ bit);
            return;
        }

        let on = !self.mark_active(bit);
        self.checkpoint(Step::Other);
        let (a, b) = self.ordered();

        for (index, block) in self.doc.blocks.iter_mut().enumerate().take(b.block + 1).skip(a.block) {
            if matches!(block.kind, Kind::Code(_)) {
                continue;
            }

            let from = if index == a.block { a.off } else { 0 };
            let to = if index == b.block { b.off } else { block.len() };

            for ch in &mut block.text[from..to] {
                if on {
                    ch.s.marks |= bit;
                } else {
                    ch.s.marks &= !bit;
                }
            }
        }
    }

    // ---------- 块格式 ----------

    fn selected_blocks(&self) -> std::ops::RangeInclusive<usize> {
        let (a, b) = self.ordered();
        a.block..=b.block
    }

    pub fn heading_active(&self, level: u8) -> bool {
        matches!(self.doc.blocks[self.head.block].kind, Kind::Heading(current) if current == level)
    }

    pub fn toggle_heading(&mut self, level: u8) {
        self.checkpoint(Step::Other);
        let on = !self.heading_active(level);

        for index in self.selected_blocks() {
            let block = &mut self.doc.blocks[index];

            if matches!(block.kind, Kind::Paragraph | Kind::Heading(_)) {
                block.kind = if on { Kind::Heading(level) } else { Kind::Paragraph };
                if on {
                    block.item = None;
                    block.quote = false;
                }
            }
        }
    }

    pub fn list_active(&self, ordered: bool) -> bool {
        self.doc.blocks[self.head.block].item.is_some_and(|item| matches!(item.kind, ListKind::Ordered) == ordered)
    }

    pub fn toggle_list(&mut self, ordered: bool) {
        self.checkpoint(Step::Other);
        let on = !self.list_active(ordered);
        let kind = if ordered { ListKind::Ordered } else { ListKind::Bullet };

        for index in self.selected_blocks() {
            let block = &mut self.doc.blocks[index];

            if !matches!(block.kind, Kind::Paragraph) {
                continue;
            }

            if on {
                let depth = block.item.map_or(0, |item| item.depth);
                block.item = Some(Item { depth, kind, start: 1, marker: true });
            } else {
                block.item = None;
            }
        }
    }

    pub fn quote_active(&self) -> bool {
        self.doc.blocks[self.head.block].quote
    }

    pub fn toggle_quote(&mut self) {
        self.checkpoint(Step::Other);
        let on = !self.quote_active();

        for index in self.selected_blocks() {
            let block = &mut self.doc.blocks[index];

            if !matches!(block.kind, Kind::Cell(_) | Kind::Rule) {
                block.quote = on;
            }
        }
    }

    /// 列表项缩进一级：前一项存在且缩进不超过它时才生效
    pub fn indent(&mut self) -> bool {
        let index = self.head.block;
        let Some(item) = self.doc.blocks[index].item else { return false };
        let previous = self.doc.blocks[..index].iter().rev().find_map(|block| block.item);

        if previous.is_some_and(|before| item.depth <= before.depth) {
            self.checkpoint(Step::Other);

            for target in self.selected_blocks() {
                if let Some(entry) = &mut self.doc.blocks[target].item {
                    entry.depth += 1;
                }
            }
        }

        true
    }

    pub fn outdent(&mut self) -> bool {
        let index = self.head.block;

        if self.doc.blocks[index].item.is_none() {
            return false;
        }

        self.checkpoint(Step::Other);
        self.outdent_block(index);
        true
    }

    /// 缩进的列表项退一级，顶层的变回段落
    fn outdent_block(&mut self, index: usize) {
        let block = &mut self.doc.blocks[index];

        match &mut block.item {
            Some(item) if item.depth > 0 => item.depth -= 1,
            _ => block.item = None,
        }
    }

    pub fn toggle_task(&mut self, index: usize) {
        self.checkpoint(Step::Other);

        if let Some(Item { kind: ListKind::Task(done), .. }) = &mut self.doc.blocks[index].item {
            *done = !*done;
        }
    }

    // ---------- 输入规则 ----------

    fn input_rules(&mut self, typed: char) {
        if !self.collapsed() {
            return;
        }

        let pos = self.head;
        let block = &self.doc.blocks[pos.block];

        if !matches!(block.kind, Kind::Paragraph | Kind::Heading(_)) && !matches!(block.kind, Kind::Code(_)) {
            return;
        }

        if matches!(block.kind, Kind::Code(_)) {
            return;
        }

        let before: String = block.slice(0, pos.off);

        if typed == ' ' && matches!(block.kind, Kind::Paragraph) {
            let prefix = before.trim_end_matches(' ');
            let kind = if !prefix.is_empty() && prefix.chars().all(|c| c == '#') && prefix.len() <= 6 {
                Some(Rule::Heading(prefix.len() as u8))
            } else if prefix == "-" || prefix == "*" || prefix == "+" {
                Some(Rule::List(ListKind::Bullet, 1))
            } else if prefix == "[]" || prefix == "[ ]" {
                Some(Rule::List(ListKind::Task(false), 1))
            } else if prefix == "[x]" || prefix == "[X]" {
                Some(Rule::List(ListKind::Task(true), 1))
            } else if prefix == ">" {
                Some(Rule::Quote)
            } else if prefix == "```" {
                Some(Rule::Code)
            } else {
                prefix
                    .strip_suffix('.')
                    .and_then(|digits| digits.parse::<u32>().ok())
                    .filter(|_| prefix.len() <= 10)
                    .map(|number| Rule::List(ListKind::Ordered, number))
            };

            if let Some(rule) = kind.filter(|rule| !self.lined || matches!(rule, Rule::Heading(1..=3) | Rule::Quote))
                && before.len() == pos.off
                && block.text[..pos.off].iter().all(|ch| ch.s == Style::default())
            {
                self.apply_rule(rule, pos);
                return;
            }
        }

        if matches!(block.kind, Kind::Paragraph) && before == "---" {
            self.doc.blocks[pos.block].text.clear();
            self.doc.blocks[pos.block].kind = Kind::Rule;
            self.doc.blocks.insert(pos.block + 1, Block::paragraph());
            self.set_caret(Pos { block: pos.block + 1, off: 0 });
            return;
        }

        for (delimiter, bit) in [("**", BOLD), ("~~", STRIKE), ("`", CODE), ("*", ITALIC), ("_", ITALIC)] {
            if self.lined && !delimiter.starts_with('*') {
                continue;
            }
            if before.ends_with(delimiter) && delimiter.starts_with(typed) && self.inline_rule(delimiter, bit) {
                return;
            }
        }
    }

    fn apply_rule(&mut self, rule: Rule, pos: Pos) {
        let block = &mut self.doc.blocks[pos.block];

        block.text.drain(..pos.off);

        match rule {
            Rule::Heading(level) => block.kind = Kind::Heading(level),
            Rule::List(kind, start) => {
                let depth = block.item.map_or(0, |item| item.depth);
                block.item = Some(Item { depth, kind, start, marker: true });
            }
            Rule::Quote => block.quote = true,
            Rule::Code => block.kind = Kind::Code(String::new()),
        }

        self.set_caret(Pos { block: pos.block, off: 0 });
    }

    /// 行内写法：光标前以 `delimiter` 结束，且之前有成对的起始标记，内容不为空、两端不是空白
    fn inline_rule(&mut self, delimiter: &str, bit: u8) -> bool {
        let pos = self.head;
        let text: Vec<char> = self.doc.blocks[pos.block].text[..pos.off].iter().map(|ch| ch.c).collect();
        let delim: Vec<char> = delimiter.chars().collect();
        let width = delim.len();

        if text.len() < width * 2 + 1 {
            return false;
        }

        let close = text.len() - width;
        let mut open = None;
        let mut index = close;

        while index >= width {
            index -= 1;
            let start = index + 1 - width;

            if text[start..start + width] == delim[..] {
                open = Some(start);
                break;
            }

            if index < width {
                break;
            }
        }

        let Some(open) = open else { return false };
        let inner = &text[open + width..close];

        if inner.is_empty() || inner[0].is_whitespace() || inner[inner.len() - 1].is_whitespace() {
            return false;
        }

        // 起始标记前是行首或空白；单字符的 `*`、`_` 不能是双字符标记的一半
        let before_ok =
            open == 0 || text[open - 1].is_whitespace() || (!delim.contains(&text[open - 1]) && !text[open - 1].is_alphanumeric());
        let single_clash =
            width == 1 && (delim[0] == '*' || delim[0] == '_') && (open > 0 && text[open - 1] == delim[0] || inner.contains(&delim[0]));

        if !before_ok || single_clash {
            return false;
        }

        let block = &mut self.doc.blocks[pos.block];

        block.text.drain(close..close + width);
        block.text.drain(open..open + width);

        let end = close - width;

        for ch in &mut block.text[open..end] {
            ch.s.marks |= bit;
        }

        self.set_caret(Pos { block: pos.block, off: end });
        self.pending = Some(0);

        true
    }

    // ---------- 粘贴 ----------

    /// 把 Markdown 解析后插入光标处：单个普通段落按行内内容并入当前块，其余按块插入
    pub fn insert_markdown(&mut self, markdown: &str) {
        self.checkpoint(Step::Other);
        self.delete_selection();

        let mut parsed = Doc::from_markdown(markdown);
        let links: Vec<String> = parsed.links.clone();

        for block in &mut parsed.blocks {
            for ch in &mut block.text {
                if ch.s.link != 0 {
                    ch.s.link = self.doc.link(&links[ch.s.link as usize - 1]);
                }
            }
        }

        let cell = self.doc.blocks[self.head.block].is_cell();
        let code = matches!(self.doc.blocks[self.head.block].kind, Kind::Code(_));
        let inline = parsed.blocks.len() == 1
            && parsed.blocks[0].kind == Kind::Paragraph
            && parsed.blocks[0].item.is_none()
            && !parsed.blocks[0].quote;

        if inline || cell || code {
            let text: Vec<Ch> = parsed.blocks.iter().flat_map(|block| block.text.iter().copied()).collect();
            let pos = self.head;
            let count = text.len();

            self.doc.blocks[pos.block].text.splice(pos.off..pos.off, text);
            self.set_caret(Pos { block: pos.block, off: pos.off + count });
            return;
        }

        let pos = self.head;
        let empty = self.doc.blocks[pos.block].is_empty()
            && matches!(self.doc.blocks[pos.block].kind, Kind::Paragraph)
            && self.doc.blocks[pos.block].item.is_none();
        let mut at = pos.block;

        if empty {
            self.doc.blocks.remove(at);
        } else {
            let tail = self.doc.blocks[pos.block].text.split_off(pos.off);

            if tail.is_empty() {
                at += 1;
            } else {
                let mut right = self.doc.blocks[pos.block].clone();
                right.text = tail;
                right.item = right.item.map(|item| Item { marker: true, ..item });
                self.doc.blocks.insert(pos.block + 1, right);
                at += 1;
            }
        }

        let count = parsed.blocks.len();
        let table_base = self.doc.new_table_id();

        for (index, mut block) in parsed.blocks.into_iter().enumerate() {
            if let Kind::Cell(cell) = &mut block.kind {
                cell.table += table_base;
            }
            self.doc.blocks.insert(at + index, block);
        }

        let last = (at + count - 1).min(self.doc.blocks.len() - 1);
        let off = self.doc.blocks[last].len();
        self.set_caret(Pos { block: last, off });
    }

    // ---------- 文本偏移 ----------

    /// 文档的平铺文本：块之间一个换行，输入法按它的 UTF-16 偏移定位
    pub fn flat(&self) -> String {
        self.doc.blocks.iter().map(Block::string).collect::<Vec<_>>().join("\n")
    }

    pub fn to_utf16(&self, pos: Pos) -> usize {
        let mut total = 0;

        for (index, block) in self.doc.blocks.iter().enumerate() {
            if index == pos.block {
                return total + block.text[..pos.off.min(block.len())].iter().map(|ch| ch.c.len_utf16()).sum::<usize>();
            }

            total += block.text.iter().map(|ch| ch.c.len_utf16()).sum::<usize>() + 1;
        }

        total
    }

    pub fn pos_at_utf16(&self, offset: usize) -> Pos {
        let mut rest = offset;

        for (index, block) in self.doc.blocks.iter().enumerate() {
            let mut units = 0;

            for (at, ch) in block.text.iter().enumerate() {
                if units >= rest {
                    return Pos { block: index, off: at };
                }
                units += ch.c.len_utf16();
            }

            if rest <= units {
                return Pos { block: index, off: block.len() };
            }

            rest -= units + 1;
        }

        let last = self.doc.blocks.len() - 1;
        Pos { block: last, off: self.doc.blocks[last].len() }
    }

    // ---------- 词与块 ----------

    pub fn word_range(&self, pos: Pos) -> (Pos, Pos) {
        let block = &self.doc.blocks[pos.block];
        let class = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                1
            } else if c.is_whitespace() {
                2
            } else {
                3
            }
        };

        if block.is_empty() {
            return (pos, pos);
        }

        let at = pos.off.min(block.len() - 1);
        let target = class(block.text[at].c);
        let mut from = at;
        let mut to = at + 1;

        // 中日文按单字处理，其余按同类字符连成一个词
        let cjk = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3040}'..='\u{30ff}').contains(&c);

        if cjk(block.text[at].c) {
            return (Pos { block: pos.block, off: at }, Pos { block: pos.block, off: at + 1 });
        }

        while from > 0 && class(block.text[from - 1].c) == target && !cjk(block.text[from - 1].c) {
            from -= 1;
        }
        while to < block.len() && class(block.text[to].c) == target && !cjk(block.text[to].c) {
            to += 1;
        }

        (Pos { block: pos.block, off: from }, Pos { block: pos.block, off: to })
    }

    /// 向左（`forward` 为假）或向右移动一个词
    pub fn word_step(&self, pos: Pos, forward: bool) -> Pos {
        let block = &self.doc.blocks[pos.block];
        let class = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                1
            } else if c.is_whitespace() {
                2
            } else {
                3
            }
        };
        let mut off = pos.off;

        if forward {
            if off >= block.len() {
                return if pos.block + 1 < self.doc.blocks.len() { Pos { block: pos.block + 1, off: 0 } } else { pos };
            }
            while off < block.len() && class(block.text[off].c) == 2 {
                off += 1;
            }
            if off < block.len() {
                let target = class(block.text[off].c);
                off += 1;
                while off < block.len() && class(block.text[off].c) == target && target != 3 {
                    off += 1;
                }
            }
        } else {
            if off == 0 {
                return if pos.block > 0 { Pos { block: pos.block - 1, off: self.doc.blocks[pos.block - 1].len() } } else { pos };
            }
            while off > 0 && class(block.text[off - 1].c) == 2 {
                off -= 1;
            }
            if off > 0 {
                let target = class(block.text[off - 1].c);
                off -= 1;
                while off > 0 && class(block.text[off - 1].c) == target && target != 3 {
                    off -= 1;
                }
            }
        }

        Pos { block: pos.block, off }
    }

    /// 上一个或下一个光标位置（左右方向键）：表格单元格按文档顺序依次经过
    pub fn step(&self, pos: Pos, forward: bool) -> Pos {
        let block = &self.doc.blocks[pos.block];

        if forward {
            if pos.off < block.len() {
                Pos { block: pos.block, off: pos.off + 1 }
            } else if pos.block + 1 < self.doc.blocks.len() {
                Pos { block: pos.block + 1, off: 0 }
            } else {
                pos
            }
        } else if pos.off > 0 {
            Pos { block: pos.block, off: pos.off - 1 }
        } else if pos.block > 0 {
            Pos { block: pos.block - 1, off: self.doc.blocks[pos.block - 1].len() }
        } else {
            pos
        }
    }

    /// Tab：表格里移到下一个单元格，列表项缩进；返回是否已处理
    pub fn tab(&mut self, backward: bool) -> bool {
        let index = self.head.block;

        if self.doc.blocks[index].is_cell() {
            let next = if backward { index.checked_sub(1) } else { Some(index + 1) };

            if let Some(next) = next.filter(|next| *next < self.doc.blocks.len() && self.doc.blocks[*next].is_cell()) {
                let off = if backward { self.doc.blocks[next].len() } else { 0 };
                self.set_caret(Pos { block: next, off });
            }

            return true;
        }

        if backward { self.outdent() } else { self.indent() }
    }
}

enum Rule {
    Heading(u8),
    List(ListKind, u32),
    Quote,
    Code,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(source: &str) -> Model {
        let mut model = Model::new(Doc::from_markdown(source));
        let last = model.doc.blocks.len() - 1;
        model.set_caret(Pos { block: last, off: model.doc.blocks[last].len() });
        model
    }

    #[test]
    fn markdown_shortcuts() {
        let mut m = model("");
        for c in "## ".chars() {
            m.insert_text(&c.to_string());
        }
        for c in "标题".chars() {
            m.insert_text(&c.to_string());
        }
        assert_eq!(m.doc.to_markdown(), "## 标题");

        m.enter();
        for c in "- a".chars() {
            m.insert_text(&c.to_string());
        }
        m.enter();
        m.insert_text("b");
        assert_eq!(m.doc.to_markdown(), "## 标题\n\n- a\n- b");

        m.enter();
        m.enter();
        assert!(m.doc.blocks[m.head.block].item.is_none());
    }

    #[test]
    fn inline_rules_and_undo() {
        let mut m = model("");
        for c in "x **bold**".chars() {
            m.insert_text(&c.to_string());
        }
        assert_eq!(m.doc.to_markdown(), "x **bold**");
        assert!(m.doc.blocks[0].text[3].s.marks & BOLD != 0);

        m.insert_text("!");
        assert_eq!(m.doc.blocks[0].text.last().unwrap().s.marks, 0);

        m.undo();
        assert!(m.doc.blocks[0].is_empty());
        m.redo();
        assert_eq!(m.doc.blocks[0].len(), 7);
    }

    #[test]
    fn backspace_merges_and_exits_structures() {
        let mut m = model("- a\n- b");
        m.set_caret(Pos { block: 1, off: 0 });
        m.backspace();
        assert!(m.doc.blocks[1].item.is_none());
        m.backspace();
        assert_eq!(m.doc.blocks.len(), 1);
        assert_eq!(m.doc.blocks[0].string(), "ab");
    }

    #[test]
    fn paste_markdown_blocks() {
        let mut m = model("前");
        m.insert_markdown("# T\n\n- x\n- y");
        assert_eq!(m.doc.to_markdown(), "前\n\n# T\n\n- x\n- y");
    }

    #[test]
    fn table_navigation_and_list_indent() {
        let mut m = model("| a | b |\n| --- | --- |\n| 1 | 2 |");
        m.set_caret(Pos { block: 0, off: 0 });
        assert!(m.tab(false));
        assert_eq!(m.head.block, 1);
        assert!(m.tab(true));
        assert_eq!(m.head.block, 0);

        let mut m = model("- a\n- b");
        m.set_caret(Pos { block: 1, off: 0 });
        m.tab(false);
        assert_eq!(m.doc.to_markdown(), "- a\n  - b");
        m.tab(true);
        assert_eq!(m.doc.to_markdown(), "- a\n- b");
    }

    #[test]
    fn pending_mark_survives_until_typing() {
        let mut m = model("");
        m.toggle_mark(BOLD);
        m.insert_text("x");
        assert!(m.doc.blocks[0].text[0].s.marks & BOLD != 0);
        m.toggle_mark(BOLD);
        m.insert_text("y");
        assert_eq!(m.doc.blocks[0].text[1].s.marks, 0);
        assert_eq!(m.doc.to_markdown(), "**x**y");
    }

    #[test]
    fn utf16_round_trip() {
        let m = model("a😀b\n\nc");
        let pos = Pos { block: 0, off: 2 };
        assert_eq!(m.pos_at_utf16(m.to_utf16(pos)), pos);
    }
}
