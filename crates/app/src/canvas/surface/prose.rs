//! 文本节点的轻量排版：标题、小标题、引用、分割线、粗体与斜体

use super::*;
use crate::stages::script::{self, spoken};

enum Block<'a> {
    Title(&'a str),
    Scene(&'a str),
    Quote(Vec<&'a str>),
    Rule,
    Body(Vec<&'a str>),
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
    let mut marks: Vec<(std::ops::Range<usize>, u8)> = vec![];
    for (c, bits) in script::inline(text) {
        let start = out.len();
        out.push(c);
        match marks.last_mut() {
            Some((range, last)) if *last == bits && range.end == start => range.end = out.len(),
            _ if bits != 0 => marks.push((start..out.len(), bits)),
            _ => {}
        }
    }
    let styles = marks.into_iter().map(|(range, bits)| {
        let style = HighlightStyle {
            font_weight: (bits & script::BOLD != 0).then_some(FontWeight::SEMIBOLD),
            font_style: (bits & script::ITALIC != 0).then_some(FontStyle::Italic),
            ..Default::default()
        };
        (range, style)
    });
    (out, styles.collect())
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
