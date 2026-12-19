//! 剧本文档的数据模型：块与行内样式，Markdown 的解析与导出；块按文档顺序平铺，表格的单元格各为一个块

use markdown::{ParseOptions, mdast::Node};

/// 行内样式的位
pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const STRIKE: u8 = 4;
pub const CODE: u8 = 8;

/// 一个字符的样式：`link` 为 0 表示没有链接，否则是 `Doc::links` 的序号加一
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub marks: u8,
    pub link: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ch {
    pub c: char,
    pub s: Style,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPos {
    pub table: u32,
    pub row: u16,
    pub col: u16,
    pub header: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Paragraph,
    Heading(u8),
    Code(String),
    Rule,
    Cell(CellPos),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Ordered,
    Task(bool),
}

/// 列表项：`marker` 为假时是上一项的后续段落；`start` 只对有序列表的第一项有意义
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub depth: u8,
    pub kind: ListKind,
    pub start: u32,
    pub marker: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    pub quote: bool,
    pub item: Option<Item>,
    pub text: Vec<Ch>,
}

impl Block {
    pub fn new(kind: Kind) -> Self {
        Self { kind, quote: false, item: None, text: Vec::new() }
    }

    pub fn paragraph() -> Self {
        Self::new(Kind::Paragraph)
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn string(&self) -> String {
        self.text.iter().map(|ch| ch.c).collect()
    }

    pub fn slice(&self, from: usize, to: usize) -> String {
        self.text[from..to].iter().map(|ch| ch.c).collect()
    }

    pub fn is_cell(&self) -> bool {
        matches!(self.kind, Kind::Cell(_))
    }

    /// 能输入文字的块
    pub fn editable(&self) -> bool {
        !matches!(self.kind, Kind::Rule)
    }
}

/// 光标位置：块序号与块内的字符序号
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub block: usize,
    pub off: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Doc {
    pub blocks: Vec<Block>,
    pub links: Vec<String>,
    next_table: u32,
}

impl Doc {
    pub fn empty() -> Self {
        Self { blocks: vec![Block::paragraph()], links: Vec::new(), next_table: 1 }
    }

    pub fn new_table_id(&mut self) -> u32 {
        let id = self.next_table;
        self.next_table += 1;
        id
    }

    pub fn link(&mut self, url: &str) -> u16 {
        if let Some(index) = self.links.iter().position(|item| item == url) {
            return index as u16 + 1;
        }
        self.links.push(url.to_owned());
        self.links.len() as u16
    }

    /// 文档是否没有任何文字
    pub fn is_blank(&self) -> bool {
        self.blocks.iter().all(|block| block.is_empty() && !matches!(block.kind, Kind::Rule))
    }

    pub fn from_markdown(source: &str) -> Self {
        let mut doc = Doc { blocks: Vec::new(), links: Vec::new(), next_table: 1 };

        if let Ok(root) = markdown::to_mdast(source, &ParseOptions::gfm()) {
            let mut context = Context::default();
            doc.walk_children(&root, &mut context);
        }

        if doc.blocks.is_empty() {
            doc.blocks.push(Block::paragraph());
        }

        doc
    }

    fn walk_children(&mut self, node: &Node, context: &mut Context) {
        if let Some(children) = node.children() {
            for child in children {
                self.walk(child, context);
            }
        }
    }

    /// 列表项里的第一个块带项目符号，其后的块是后续段落
    fn take_item(&self, context: &mut Context) -> Option<Item> {
        let item = context.item?;
        let current = Item { marker: context.marker, ..item };
        context.marker = false;
        Some(current)
    }

    fn walk(&mut self, node: &Node, context: &mut Context) {
        match node {
            Node::Paragraph(paragraph) => {
                let mut block = Block::paragraph();
                block.quote = context.quote;
                block.item = self.take_item(context);
                block.text = self.inline(&paragraph.children);
                self.blocks.push(block);
            }
            Node::Heading(heading) => {
                let mut block = Block::new(Kind::Heading(heading.depth.clamp(1, 6)));
                block.quote = context.quote;
                block.text = self.inline(&heading.children);
                self.blocks.push(block);
            }
            Node::Blockquote(_) => {
                let saved = context.quote;
                context.quote = true;
                self.walk_children(node, context);
                context.quote = saved;
            }
            Node::List(list) => {
                let depth = context.depth;
                let outer = (context.item, context.marker);

                for (index, child) in list.children.iter().enumerate() {
                    let Node::ListItem(entry) = child else { continue };
                    let kind = match (list.ordered, entry.checked) {
                        (_, Some(done)) => ListKind::Task(done),
                        (true, None) => ListKind::Ordered,
                        (false, None) => ListKind::Bullet,
                    };

                    context.item = Some(Item { depth, kind, start: if index == 0 { list.start.unwrap_or(1) } else { 1 }, marker: true });
                    context.marker = true;
                    context.depth = depth + 1;
                    self.walk_children(child, context);
                    context.depth = depth;
                }

                context.item = outer.0;
                context.marker = outer.1;
            }
            Node::Code(code) => {
                let mut block = Block::new(Kind::Code(code.lang.clone().unwrap_or_default()));
                block.quote = context.quote;
                block.text = code.value.chars().map(|c| Ch { c, s: Style::default() }).collect();
                self.blocks.push(block);
            }
            Node::ThematicBreak(_) => self.blocks.push(Block::new(Kind::Rule)),
            Node::Table(table) => {
                let id = self.new_table_id();

                for (row, line) in table.children.iter().enumerate() {
                    let Node::TableRow(line) = line else { continue };

                    for (col, cell) in line.children.iter().enumerate() {
                        let Node::TableCell(cell) = cell else { continue };
                        let mut block = Block::new(Kind::Cell(CellPos { table: id, row: row as u16, col: col as u16, header: row == 0 }));
                        block.text = self.inline(&cell.children);
                        self.blocks.push(block);
                    }
                }
            }
            Node::Html(html) => {
                let mut block = Block::paragraph();
                block.quote = context.quote;
                block.item = self.take_item(context);
                block.text = html.value.chars().map(|c| Ch { c, s: Style::default() }).collect();
                self.blocks.push(block);
            }
            Node::Root(_) | Node::ListItem(_) => self.walk_children(node, context),
            _ => {}
        }
    }

    fn inline(&mut self, nodes: &[Node]) -> Vec<Ch> {
        let mut out = Vec::new();
        self.inline_into(nodes, Style::default(), &mut out);
        out
    }

    fn inline_into(&mut self, nodes: &[Node], style: Style, out: &mut Vec<Ch>) {
        for node in nodes {
            match node {
                Node::Text(text) => out.extend(text.value.chars().map(|c| Ch { c, s: style })),
                Node::Strong(item) => self.inline_into(&item.children, Style { marks: style.marks | BOLD, ..style }, out),
                Node::Emphasis(item) => self.inline_into(&item.children, Style { marks: style.marks | ITALIC, ..style }, out),
                Node::Delete(item) => self.inline_into(&item.children, Style { marks: style.marks | STRIKE, ..style }, out),
                Node::InlineCode(code) => out.extend(code.value.chars().map(|c| Ch { c, s: Style { marks: style.marks | CODE, ..style } })),
                Node::Link(link) => {
                    let id = self.link(&link.url);
                    self.inline_into(&link.children, Style { link: id, ..style }, out);
                }
                Node::Break(_) => out.push(Ch { c: '\n', s: style }),
                Node::Image(image) => out.extend(image.alt.chars().map(|c| Ch { c, s: style })),
                Node::Html(html) => out.extend(html.value.chars().map(|c| Ch { c, s: style })),
                other => {
                    if let Some(children) = other.children() {
                        self.inline_into(children, style, out);
                    }
                }
            }
        }
    }

    // ---------- 导出 ----------

    pub fn to_markdown(&self) -> String {
        self.range_markdown(&self.blocks)
    }

    /// 把一段块导出为 Markdown：顶层块之间空一行，连续的列表项与引用行之间不空
    pub fn range_markdown(&self, blocks: &[Block]) -> String {
        let mut out = String::new();
        let mut index = 0;
        let mut previous: Option<&Block> = None;
        let mut numbers: Vec<u32> = Vec::new();
        let mut top_ordered: Option<bool> = None;

        while index < blocks.len() {
            let block = &blocks[index];

            if let Kind::Cell(cell) = block.kind {
                let mut end = index;
                while end < blocks.len() && matches!(blocks[end].kind, Kind::Cell(other) if other.table == cell.table) {
                    end += 1;
                }

                if previous.is_some() {
                    out.push_str("\n\n");
                }
                out.push_str(&self.table_markdown(&blocks[index..end]));
                previous = Some(&blocks[end - 1]);
                index = end;
                numbers.clear();
                continue;
            }

            let tight = previous.is_some_and(|before| before.item.is_some()) && block.item.is_some_and(|now| now.marker && (now.depth > 0 || top_ordered.is_none_or(|ordered| ordered == (now.kind == ListKind::Ordered))));

            if let Some(item) = block.item.filter(|item| item.depth == 0 && item.marker) {
                top_ordered = Some(item.kind == ListKind::Ordered);
            } else if block.item.is_none() {
                top_ordered = None;
            }

            if previous.is_some() {
                out.push_str(if tight { "\n" } else { "\n\n" });
            }

            let line = self.block_markdown(block, &mut numbers);
            out.push_str(&line);
            previous = Some(block);
            index += 1;
        }

        out
    }

    fn block_markdown(&self, block: &Block, numbers: &mut Vec<u32>) -> String {
        let body = match &block.kind {
            Kind::Rule => "---".to_owned(),
            Kind::Code(lang) => {
                let text = block.string();
                let fence = "`".repeat(3.max(longest_run(&text, '`') + 1));
                format!("{fence}{lang}\n{text}\n{fence}")
            }
            Kind::Heading(level) => format!("{} {}", "#".repeat(*level as usize), self.inline_markdown(&block.text, false)),
            _ => {
                let text = self.inline_markdown(&block.text, false);
                escape_start(&text)
            }
        };

        let mut prefix = String::new();
        let mut continuation = String::new();

        if let Some(item) = block.item {
            numbers.truncate(item.depth as usize + 1);
            while numbers.len() <= item.depth as usize {
                numbers.push(0);
            }

            let indent = "  ".repeat(item.depth as usize);
            let marker = match item.kind {
                ListKind::Bullet => "- ".to_owned(),
                ListKind::Task(done) => format!("- [{}] ", if done { 'x' } else { ' ' }),
                ListKind::Ordered => {
                    let slot = &mut numbers[item.depth as usize];
                    *slot = if *slot == 0 { item.start.max(1) } else { *slot + 1 };
                    format!("{}. ", slot)
                }
            };

            if item.marker {
                prefix = format!("{indent}{marker}");
            } else {
                prefix = format!("{indent}{}", " ".repeat(marker.len()));
            }
            continuation = format!("{indent}{}", " ".repeat(marker.len()));
        } else {
            numbers.clear();
        }

        let quote = if block.quote { "> " } else { "" };
        let mut lines = body.split('\n');
        let mut out = String::new();

        if let Some(first) = lines.next() {
            out.push_str(&format!("{quote}{prefix}{first}"));
        }
        for line in lines {
            out.push('\n');
            out.push_str(&format!("{quote}{continuation}{line}"));
        }

        out
    }

    fn table_markdown(&self, cells: &[Block]) -> String {
        let mut rows: Vec<Vec<String>> = Vec::new();

        for block in cells {
            let Kind::Cell(cell) = block.kind else { continue };

            while rows.len() <= cell.row as usize {
                rows.push(Vec::new());
            }

            let text = self.inline_markdown(&block.text, true).replace('\n', " ").replace('|', "\\|");
            let row = &mut rows[cell.row as usize];

            while row.len() < cell.col as usize {
                row.push(String::new());
            }
            row.push(text);
        }

        let columns = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let mut lines = Vec::new();

        for (index, row) in rows.iter().enumerate() {
            let mut row = row.clone();
            row.resize(columns, String::new());
            lines.push(format!("| {} |", row.join(" | ")));

            if index == 0 {
                lines.push(format!("| {} |", vec!["---"; columns].join(" | ")));
            }
        }

        lines.join("\n")
    }

    /// 行内内容导出：样式的起止用成对的标记，标记两侧的空白移到标记之外
    pub fn inline_markdown(&self, text: &[Ch], table: bool) -> String {
        let mut text: Vec<Ch> = text.to_vec();

        // 首尾的空白不带样式，否则标记与文字之间有空格时解析不出来
        let mut start = 0;
        while start < text.len() {
            let mut end = start;
            while end < text.len() && text[end].s == text[start].s {
                end += 1;
            }

            if text[start].s != Style::default() && text[start].s.marks & CODE == 0 {
                let mut a = start;
                while a < end && text[a].c.is_whitespace() {
                    text[a].s = Style::default();
                    a += 1;
                }
                let mut b = end;
                while b > a && text[b - 1].c.is_whitespace() {
                    text[b - 1].s = Style::default();
                    b -= 1;
                }
            }

            start = end;
        }

        let mut out = String::new();
        let mut open: Vec<Mark> = Vec::new();
        let mut index = 0;

        while index <= text.len() {
            let wanted: Vec<Mark> = match text.get(index) {
                Some(ch) => marks_of(ch.s),
                None => Vec::new(),
            };

            // 关到不再需要的那一层为止
            let keep = open.iter().zip(wanted.iter()).take_while(|(a, b)| a == b).count();
            while open.len() > keep {
                let mark = open.pop().unwrap();
                out.push_str(&self.close_mark(mark));
            }
            for mark in &wanted[keep..] {
                out.push_str(&self.open_mark(*mark));
                open.push(*mark);
            }

            let Some(ch) = text.get(index) else { break };

            if ch.s.marks & CODE != 0 {
                out.push(ch.c);
            } else {
                push_escaped(&mut out, ch.c, text.get(index.wrapping_sub(1)).filter(|_| index > 0).map(|prev| prev.c), text.get(index + 1).map(|next| next.c), table);
            }

            index += 1;
        }

        out
    }

    fn open_mark(&self, mark: Mark) -> String {
        match mark {
            Mark::Link(_) => "[".to_owned(),
            Mark::Bold => "**".to_owned(),
            Mark::Strike => "~~".to_owned(),
            Mark::Italic => "*".to_owned(),
            Mark::Code => "`".to_owned(),
        }
    }

    fn close_mark(&self, mark: Mark) -> String {
        match mark {
            Mark::Link(id) => format!("]({})", self.links.get(id as usize - 1).map(String::as_str).unwrap_or_default()),
            Mark::Bold => "**".to_owned(),
            Mark::Strike => "~~".to_owned(),
            Mark::Italic => "*".to_owned(),
            Mark::Code => "`".to_owned(),
        }
    }
}

#[derive(Default)]
struct Context {
    quote: bool,
    depth: u8,
    item: Option<Item>,
    marker: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Link(u16),
    Bold,
    Strike,
    Italic,
    Code,
}

fn marks_of(style: Style) -> Vec<Mark> {
    let mut marks = Vec::new();

    if style.link != 0 {
        marks.push(Mark::Link(style.link));
    }
    if style.marks & BOLD != 0 {
        marks.push(Mark::Bold);
    }
    if style.marks & STRIKE != 0 {
        marks.push(Mark::Strike);
    }
    if style.marks & ITALIC != 0 {
        marks.push(Mark::Italic);
    }
    if style.marks & CODE != 0 {
        marks.push(Mark::Code);
    }

    marks
}

fn longest_run(text: &str, target: char) -> usize {
    let mut best = 0;
    let mut run = 0;

    for c in text.chars() {
        if c == target {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }

    best
}

fn push_escaped(out: &mut String, c: char, previous: Option<char>, next: Option<char>, table: bool) {
    let word = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);

    let escape = match c {
        '\\' | '*' | '`' | '[' | ']' | '~' => true,
        '_' => !(word(previous) && word(next)),
        '<' => next.is_some_and(|n| n.is_alphabetic() || n == '/' || n == '!'),
        '|' => table,
        _ => false,
    };

    if escape && !(c == '|' && table) {
        out.push('\\');
    }

    out.push(c);
}

/// 段落开头会被解析成块语法的写法前加反斜杠
fn escape_start(text: &str) -> String {
    let trimmed = text.trim_start();
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    let ordered = digits > 0 && digits < 10 && matches!(trimmed[digits..].chars().next(), Some('.' | ')')) && trimmed[digits + 1..].starts_with(' ');
    let rule = !trimmed.is_empty() && trimmed.chars().all(|c| c == '-' || c == '_' || c == ' ') && trimmed.chars().filter(|c| *c != ' ').count() >= 3;

    if trimmed.starts_with('#') || trimmed.starts_with('>') || trimmed.starts_with("- ") || trimmed.starts_with("+ ") || trimmed.starts_with("```") || rule || trimmed == "-" {
        return format!("\\{text}");
    }

    if ordered {
        let position = text.len() - trimmed.len() + digits;
        return format!("{}\\{}", &text[..position], &text[position..]);
    }

    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(source: &str) -> String {
        Doc::from_markdown(source).to_markdown()
    }

    #[test]
    fn round_trip_is_stable() {
        let source = "# 标题\n\n正文 **粗** 与 *斜* 和 ~~删~~ 以及 `code`，[链接](https://a.b/c)。\n\n- 一\n  - 二\n- [x] 三\n- [ ] 四\n\n1. 甲\n2. 乙\n\n> 引用\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n---\n\n```\ncode\n```";
        let once = round(source);

        assert_eq!(once, source);
        assert_eq!(round(&once), once);
    }

    #[test]
    fn parses_structure() {
        let doc = Doc::from_markdown("## 题\n\n- a\n- b\n\n1. x");

        assert_eq!(doc.blocks.len(), 4);
        assert_eq!(doc.blocks[0].kind, Kind::Heading(2));
        assert!(matches!(doc.blocks[1].item, Some(Item { kind: ListKind::Bullet, depth: 0, .. })));
        assert!(matches!(doc.blocks[3].item, Some(Item { kind: ListKind::Ordered, .. })));
    }

    #[test]
    fn escapes_block_syntax() {
        let mut doc = Doc::empty();
        doc.blocks[0].text = "# not heading".chars().map(|c| Ch { c, s: Style::default() }).collect();

        assert_eq!(Doc::from_markdown(&doc.to_markdown()).blocks[0].kind, Kind::Paragraph);
    }
}
