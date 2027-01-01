//! 文本节点的轻量排版：标题、小标题、引用、分割线、粗体与斜体

use super::*;

enum Block<'a> {
    Title(&'a str),
    Scene(&'a str),
    Quote(Vec<&'a str>),
    Rule,
    Body(Vec<&'a str>),
}

/// 整行都在引号里的对白按引用显示
fn spoken(line: &str) -> bool {
    line.chars().count() <= 60 && matches!((line.chars().next(), line.chars().last()), (Some('“'), Some('”')) | (Some('「'), Some('」')))
}

fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut found = vec![];
    for line in text.lines() {
        let line = line.trim_end();
        let trimmed = line.trim_start();
        if let Some(title) = trimmed.strip_prefix("# ") {
            found.push(Block::Title(title));
        } else if let Some(scene) = trimmed.strip_prefix("## ").or_else(|| trimmed.strip_prefix("### ")) {
            found.push(Block::Scene(scene));
        } else if matches!(trimmed, "---" | "***" | "___") {
            found.push(Block::Rule);
        } else if let Some(quote) = trimmed.strip_prefix('>').map(str::trim_start).or_else(|| spoken(trimmed).then_some(trimmed)) {
            match found.last_mut() {
                Some(Block::Quote(lines)) => lines.push(quote),
                _ => found.push(Block::Quote(vec![quote])),
            }
        } else {
            match found.last_mut() {
                Some(Block::Body(lines)) => lines.push(line),
                _ => found.push(Block::Body(vec![line])),
            }
        }
    }
    found
}

/// 去掉粗体与斜体标记，返回文字与各段样式
fn inline(text: &str) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let mut out = String::with_capacity(text.len());
    let mut marks = vec![];
    let mut rest = text;
    while let Some(at) = rest.find('*') {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        let mark = if tail.starts_with("**") { "**" } else { "*" };
        let inner = &tail[mark.len()..];
        let end = inner.find(mark).filter(|end| *end > 0 && !inner[..*end].contains('\n'));
        let Some(end) = end else {
            out.push_str(mark);
            rest = inner;
            continue;
        };
        let start = out.len();
        out.push_str(&inner[..end]);
        let style = if mark == "**" {
            HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() }
        } else {
            HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() }
        };
        marks.push((start..out.len(), style));
        rest = &inner[end + mark.len()..];
    }
    out.push_str(rest);
    (out, marks)
}

/// `factor` 为 1 时正文 14/20。正文超过 `rows` 行时省略
pub(in crate::canvas) fn prose(text: &str, factor: f32, rows: Option<usize>, p: Palette) -> Div {
    let blocks = blocks(text);
    let only = blocks.len() == 1;
    let sized = |size: f32, line: f32| div().text_size(px((size * factor).max(4.))).line_height(px((line * factor).max(6.)));
    let styled = |text: &str| {
        let (text, marks) = inline(text);
        StyledText::new(text).with_highlights(marks)
    };
    div().v_flex().w_full().text_color(p.primary).children(blocks.into_iter().map(|block| {
        match block {
            Block::Title(text) => sized(20., 28.)
                .font_family(crate::theme::SERIF)
                .font_weight(FontWeight::BOLD)
                .pb(px(6. * factor))
                .child(styled(text))
                .into_any_element(),
            Block::Scene(text) => sized(12., 16.).text_color(p.accent).pb(px(6. * factor)).child(styled(text)).into_any_element(),
            Block::Rule => div().flex_none().h(px(1.)).my(px(7. * factor)).bg(p.border).opacity(0.7).into_any_element(),
            Block::Quote(lines) => {
                let speaker = lines.len() > 1;
                div()
                    .flex_none()
                    .my(px(4. * factor))
                    .pl(px(10. * factor))
                    .border_l(px((2. * factor).max(1.)))
                    .border_color(p.accent)
                    .v_flex()
                    .children(lines.into_iter().enumerate().map(|(index, line)| {
                        if speaker && index == 0 {
                            sized(12., 18.).text_color(p.secondary).child(styled(line))
                        } else {
                            sized(14., 20.).font_family(crate::theme::SERIF).font_weight(FontWeight::BOLD).child(styled(line))
                        }
                    }))
                    .into_any_element()
            }
            Block::Body(lines) => sized(14., 20.)
                .when_some(rows.filter(|_| only), |d, rows| d.line_clamp(rows).text_ellipsis())
                .child(styled(&lines.join("\n")))
                .into_any_element(),
        }
    }))
}
