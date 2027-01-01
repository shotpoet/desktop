//! 画布文本与块的对应：一行对应一个块，未改动的行原样写回

use super::doc::{BOLD, Block, Ch, Doc, ITALIC, Kind, Style};

/// 标记的写法与对应的样式位，长的在前
const MARKERS: [(&str, u8); 3] = [("***", BOLD | ITALIC), ("**", BOLD), ("*", ITALIC)];

/// 取出 `*`、`**` 与 `***` 标记的粗体和斜体，没有成对的标记按原文保留
pub(crate) fn inline(text: &str) -> Vec<(char, u8)> {
    let mut out = Vec::with_capacity(text.len());
    parse(text, 0, &mut out);
    out
}

fn parse(mut rest: &str, marks: u8, out: &mut Vec<(char, u8)>) {
    while let Some(at) = rest.find('*') {
        out.extend(rest[..at].chars().map(|c| (c, marks)));
        let tail = &rest[at..];
        let found = MARKERS.iter().find_map(|(marker, bits)| {
            let inner = tail.strip_prefix(marker).filter(|_| marks & bits == 0)?;
            closing(inner, marker).map(|end| (&inner[..end], &inner[end + marker.len()..], *bits))
        });
        match found {
            Some((inner, after, bits)) => {
                parse(inner, marks | bits, out);
                rest = after;
            }
            None => {
                let run = tail.len() - tail.trim_start_matches('*').len();
                out.extend(tail[..run].chars().map(|c| (c, marks)));
                rest = &tail[run..];
            }
        }
    }
    out.extend(rest.chars().map(|c| (c, marks)));
}

/// 结束标记在 `inner` 中的位置。三个星号连写时，里面还有未结束的斜体则先结束斜体
fn closing(inner: &str, marker: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = inner[from..].find('*').map(|at| at + from) {
        let run = inner[at..].len() - inner[at..].trim_start_matches('*').len();
        let open = inner[..at].split("**").map(|part| part.matches('*').count()).sum::<usize>() % 2 == 1;
        let end = match (marker.len(), run) {
            (2, 3) if open => Some(at + 1),
            (1, 3) if inner[..at].matches("**").count() % 2 == 1 => Some(at + 2),
            (1, 2) => None,
            (width, run) if run >= width => Some(at),
            _ => None,
        };
        if let Some(end) = end.filter(|end| *end > 0) {
            return Some(end);
        }
        from = at + run;
    }
    None
}

impl Doc {
    pub fn from_lines(source: &str) -> Self {
        let mut doc = Doc::empty();
        doc.blocks = source.split('\n').map(|line| block(line.trim_end_matches('\r'))).collect();
        doc
    }

    pub fn to_lines(&self) -> String {
        lines(&self.blocks)
    }
}

fn block(line: &str) -> Block {
    let trimmed = line.trim_start();
    if matches!(trimmed.trim_end(), "---" | "***" | "___") {
        return Block::new(Kind::Rule);
    }
    let heading = (1..=3).find_map(|level| Some((level, trimmed.strip_prefix(&"#".repeat(level))?.strip_prefix(' ')?)));
    let (mut block, text) = if let Some((level, text)) = heading {
        (Block::new(Kind::Heading(level as u8)), text)
    } else if let Some(text) = trimmed.strip_prefix('>') {
        let mut block = Block::paragraph();
        block.quote = true;
        (block, text.strip_prefix(' ').unwrap_or(text))
    } else {
        (Block::paragraph(), line)
    };
    block.text = inline(text).into_iter().map(|(c, marks)| Ch { c, s: Style { marks, link: 0 } }).collect();
    block
}

pub(super) fn lines(blocks: &[Block]) -> String {
    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match block.kind {
            Kind::Rule => {
                out.push_str("---");
                continue;
            }
            Kind::Heading(level) => {
                out.push_str(&"#".repeat(level.clamp(1, 3) as usize));
                out.push(' ');
            }
            _ if block.quote => out.push_str("> "),
            _ => {}
        }
        write(&block.text, &mut out);
    }
    out
}

/// 写出带标记的文字。样式两端的空白不带标记，先开始的样式后结束
fn write(text: &[Ch], out: &mut String) {
    let mut marks: Vec<u8> = text.iter().map(|ch| ch.s.marks & (BOLD | ITALIC)).collect();
    for bit in [BOLD, ITALIC] {
        let mut at = 0;
        while at < marks.len() {
            if marks[at] & bit == 0 {
                at += 1;
                continue;
            }
            let end = marks[at..].iter().position(|m| m & bit == 0).map_or(marks.len(), |n| at + n);
            let blank = |index: &usize| text[*index].c.is_whitespace();
            let head = (at..end).take_while(blank).count();
            let tail = (at + head..end).rev().take_while(blank).count();
            for index in (at..at + head).chain(end - tail..end) {
                marks[index] &= !bit;
            }
            at = end;
        }
    }
    let marker = |bit: u8| if bit == BOLD { "**" } else { "*" };
    let mut open: Vec<u8> = vec![];
    for (index, ch) in text.iter().enumerate() {
        let now = marks[index];
        if let Some(from) = open.iter().position(|bit| now & bit == 0) {
            for bit in open.drain(from..).rev() {
                out.push_str(marker(bit));
            }
        }
        let mut starting: Vec<u8> = [BOLD, ITALIC].into_iter().filter(|bit| now & bit != 0 && !open.contains(bit)).collect();
        // 同时开始时，持续较长的在外层
        starting.sort_by_key(|bit| std::cmp::Reverse(marks[index..].iter().take_while(|m| *m & bit != 0).count()));
        for bit in starting {
            out.push_str(marker(bit));
            open.push(bit);
        }
        out.push(ch.c);
    }
    for bit in open.into_iter().rev() {
        out.push_str(marker(bit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip() {
        for source in [
            "",
            "# 第八集\n## 第三场\n午夜，**钟声**响起。\n\n> 阿德里安（画外音）\n> “克拉拉，*等一等*。”\n---\n她停下",
            "- 列表\n1. 编号\n  缩进",
            "**a *b* c**\n***x***\n**粗***斜*",
            "2 * 3 = 6\n**没有结束\n*a **b** c*",
        ] {
            assert_eq!(Doc::from_lines(source).to_lines(), source);
        }
    }

    #[test]
    fn marks_exclude_outer_spaces() {
        let mut doc = Doc::from_lines("a b c");
        for ch in &mut doc.blocks[0].text[1..4] {
            ch.s.marks = BOLD;
        }
        assert_eq!(doc.to_lines(), "a **b** c");
    }
}
