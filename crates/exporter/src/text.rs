//! 文字片段渲染：按成片尺寸排版并画成透明 PNG，与旧客户端 `text.ts` 的 `layoutText`、`drawText` 同一套规则（字号为画面高度的比例，描边、阴影、背景条、对齐、行高与文字框宽度换行）

use std::collections::HashMap;
use std::sync::Arc;

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use image::RgbaImage;
use shotpoet_editor::TextStyle;

use crate::error::ExportError;

/// 无衬线、衬线、圆体与等宽四类字体栈，与旧客户端一致（只列 macOS、Windows 与常见 Linux 上的字体）
fn stack(name: &str) -> Vec<String> {
    let list: &[&str] = match name {
        "serif" => &["Times New Roman", "Songti SC", "Noto Serif CJK SC", "SimSun"],
        "rounded" => &["SF Pro Rounded", "Hiragino Maru Gothic ProN", "Yuanti SC"],
        "mono" => &["SF Mono", "Menlo", "Noto Sans Mono CJK SC"],
        "sans" => &["SF Pro Text", "PingFang SC", "Hiragino Sans", "Noto Sans CJK SC", "Microsoft YaHei"],
        other => return vec![other.to_owned()],
    };

    list.iter().map(|name| (*name).to_owned()).collect()
}

/// 找不到指定字体或字体缺字时依次回退的系统字体，要能显示中日韩
const FALLBACKS: [&str; 14] = [
    "PingFang SC",
    "PingFang TC",
    "Hiragino Sans GB",
    "Hiragino Sans",
    "Heiti SC",
    "STHeiti",
    "Helvetica Neue",
    "Helvetica",
    "Arial Unicode MS",
    "Arial",
    "Microsoft YaHei",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "DejaVu Sans",
];

/// 系统字体库：第一次用到文字时才加载
pub struct FontBook {
    db: Database,
    loaded: HashMap<fontdb::ID, Option<Arc<FontVec>>>,
}

impl FontBook {
    pub fn load() -> Self {
        let mut db = Database::new();

        db.load_system_fonts();

        Self { db, loaded: HashMap::new() }
    }

    fn face(&mut self, id: fontdb::ID) -> Option<Arc<FontVec>> {
        self.loaded
            .entry(id)
            .or_insert_with(|| {
                self.db.with_face_data(id, |data, index| FontVec::try_from_vec_and_index(data.to_vec(), index).ok().map(Arc::new)).flatten()
            })
            .clone()
    }

    /// 样式对应的字体链：先是指定字体栈，再是回退字体；同一个面只留一份
    fn chain(&mut self, style: &TextStyle) -> Vec<Arc<FontVec>> {
        let mut ids: Vec<fontdb::ID> = Vec::new();
        let wanted = stack(&style.font);

        for name in wanted.iter().map(String::as_str).chain(FALLBACKS) {
            let query = Query {
                families: &[Family::Name(name)],
                weight: Weight(style.weight),
                stretch: Stretch::Normal,
                style: if style.italic == Some(true) { Style::Italic } else { Style::Normal },
            };

            if let Some(id) = self.db.query(&query).filter(|id| !ids.contains(id)) {
                ids.push(id);
            }
        }

        ids.into_iter().filter_map(|id| self.face(id)).collect()
    }
}

#[derive(Clone, Copy, Debug)]
struct Color {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

/// 解析 `#rgb`、`#rrggbb`、`#rrggbbaa`、`rgb()`、`rgba()` 与常用颜色名，解析不了取 `fallback`
fn parse_color(text: &str, fallback: Color) -> Color {
    let text = text.trim().to_ascii_lowercase();

    if let Some(hex) = text.strip_prefix('#') {
        let digits: Option<Vec<u32>> = hex.chars().map(|digit| digit.to_digit(16)).collect();
        let Some(digits) = digits else { return fallback };
        let byte = |high: u32, low: u32| (high * 16 + low) as f32 / 255.0;

        return match digits.len() {
            3 => Color { r: byte(digits[0], digits[0]), g: byte(digits[1], digits[1]), b: byte(digits[2], digits[2]), a: 1.0 },
            6 | 8 => Color {
                r: byte(digits[0], digits[1]),
                g: byte(digits[2], digits[3]),
                b: byte(digits[4], digits[5]),
                a: if digits.len() == 8 { byte(digits[6], digits[7]) } else { 1.0 },
            },
            _ => fallback,
        };
    }

    if let Some(body) = text.strip_prefix("rgba(").or_else(|| text.strip_prefix("rgb(")).and_then(|rest| rest.strip_suffix(')')) {
        let parts: Vec<f32> = body.split(',').filter_map(|part| part.trim().parse().ok()).collect();

        if parts.len() >= 3 {
            return Color { r: parts[0] / 255.0, g: parts[1] / 255.0, b: parts[2] / 255.0, a: parts.get(3).copied().unwrap_or(1.0) };
        }

        return fallback;
    }

    match text.as_str() {
        "white" => WHITE,
        "black" => BLACK,
        "red" => Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 },
        "green" => Color { r: 0.0, g: 0.5, b: 0.0, a: 1.0 },
        "blue" => Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 },
        "yellow" => Color { r: 1.0, g: 1.0, b: 0.0, a: 1.0 },
        "transparent" => Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 },
        _ => fallback,
    }
}

/// 中日韩文字逐字可断行，其余按词断行
fn is_wide(ch: char) -> bool {
    matches!(ch as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}

fn tokens(text: &str) -> Vec<String> {
    let mut list = Vec::new();
    let mut word = String::new();

    for ch in text.chars() {
        if is_wide(ch) {
            if !word.is_empty() {
                list.push(std::mem::take(&mut word));
            }

            list.push(ch.to_string());
        } else if ch == ' ' {
            word.push(ch);
            list.push(std::mem::take(&mut word));
        } else {
            word.push(ch);
        }
    }

    if !word.is_empty() {
        list.push(word);
    }

    list
}

/// 带回退的量字：每个字符取字体链里第一个有这个字的字体
struct Face<'a> {
    fonts: &'a [Arc<FontVec>],
    pixels: f32,
}

impl Face<'_> {
    fn scale(&self, font: &FontVec) -> PxScale {
        // 字号按 em 方块算：`PxScale` 是上升加下降的高度
        PxScale::from(self.pixels * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0))
    }

    fn pick(&self, ch: char) -> (usize, GlyphId) {
        for (index, font) in self.fonts.iter().enumerate() {
            let id = font.glyph_id(ch);

            if id.0 != 0 {
                return (index, id);
            }
        }

        (0, GlyphId(0))
    }

    fn advance(&self, ch: char) -> f32 {
        let (index, id) = self.pick(ch);
        let font = &self.fonts[index];

        font.as_scaled(self.scale(font)).h_advance(id)
    }

    fn width(&self, text: &str) -> f32 {
        text.chars().map(|ch| self.advance(ch)).sum()
    }
}

/// 按文字框宽度断行：先按换行符分段，每段按词（中日韩逐字）填满一行；单个词超出宽度时按字拆开
fn wrap(face: &Face, text: &str, width: f32) -> Vec<String> {
    let mut lines = Vec::new();

    let push = |lines: &mut Vec<String>, line: &str| {
        let mut piece = String::new();

        for ch in line.trim_end().chars() {
            if !piece.is_empty() && face.width(&piece) + face.advance(ch) > width {
                lines.push(std::mem::take(&mut piece));
            }

            piece.push(ch);
        }

        lines.push(piece);
    };

    for paragraph in text.split('\n') {
        let mut line = String::new();

        for token in tokens(paragraph) {
            let candidate = format!("{line}{token}");

            if line.is_empty() || face.width(candidate.trim_end()) <= width {
                line = candidate;

                continue;
            }

            push(&mut lines, &line);
            line = token;
        }

        push(&mut lines, &line);
    }

    lines
}

/// 单通道的覆盖度图
struct Mask {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

impl Mask {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height, data: vec![0.0; width * height] }
    }

    /// 向外扩 `radius` 像素（圆形结构元素）：描边的外缘
    fn dilate(&self, radius: f32) -> Mask {
        let reach = radius.ceil() as i32;
        let mut offsets = Vec::new();

        for dy in -reach..=reach {
            for dx in -reach..=reach {
                if ((dx * dx + dy * dy) as f32).sqrt() <= radius + 0.25 {
                    offsets.push((dx, dy));
                }
            }
        }

        let mut out = Mask::new(self.width, self.height);

        for y in 0..self.height {
            for x in 0..self.width {
                let value = self.data[y * self.width + x];

                if value <= 0.01 {
                    continue;
                }

                for &(dx, dy) in &offsets {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);

                    if nx < 0 || ny < 0 || nx >= self.width as i32 || ny >= self.height as i32 {
                        continue;
                    }

                    let cell = &mut out.data[ny as usize * self.width + nx as usize];

                    *cell = cell.max(value);
                }
            }
        }

        out
    }

    /// 高斯模糊并整体下移 `dy` 像素：阴影
    fn shadow(&self, sigma: f32, dy: i32) -> Mask {
        let reach = (sigma * 3.0).ceil() as i32;
        let kernel: Vec<f32> = (-reach..=reach).map(|i| (-((i * i) as f32) / (2.0 * sigma.max(0.01).powi(2))).exp()).collect();
        let total: f32 = kernel.iter().sum();
        let (w, h) = (self.width as i32, self.height as i32);
        let mut horizontal = Mask::new(self.width, self.height);

        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;

                for (k, weight) in kernel.iter().enumerate() {
                    let nx = x + k as i32 - reach;

                    if nx >= 0 && nx < w {
                        sum += self.data[(y * w + nx) as usize] * weight;
                    }
                }

                horizontal.data[(y * w + x) as usize] = sum / total;
            }
        }

        let mut out = Mask::new(self.width, self.height);

        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;

                for (k, weight) in kernel.iter().enumerate() {
                    let ny = y + k as i32 - reach - dy;

                    if ny >= 0 && ny < h {
                        sum += horizontal.data[(ny * w + x) as usize] * weight;
                    }
                }

                out.data[(y * w + x) as usize] = sum / total;
            }
        }

        out
    }
}

/// 预乘 alpha 的画布
struct Canvas {
    width: usize,
    data: Vec<[f32; 4]>,
}

impl Canvas {
    fn paint(&mut self, mask: &Mask, color: Color, opacity: f32) {
        for (cell, coverage) in self.data.iter_mut().zip(&mask.data) {
            let alpha = coverage.clamp(0.0, 1.0) * color.a * opacity;

            if alpha <= 0.0 {
                continue;
            }

            let keep = 1.0 - alpha;

            *cell = [
                color.r * alpha + cell[0] * keep,
                color.g * alpha + cell[1] * keep,
                color.b * alpha + cell[2] * keep,
                alpha + cell[3] * keep,
            ];
        }
    }
}

/// 圆角矩形的覆盖度（带 1 像素抗锯齿）
fn rounded_rect(width: usize, height: usize, radius: f32) -> Mask {
    let mut mask = Mask::new(width, height);
    let (half_w, half_h) = (width as f32 / 2.0, height as f32 / 2.0);
    let radius = radius.min(half_w).min(half_h);

    for y in 0..height {
        for x in 0..width {
            let (px, py) = ((x as f32 + 0.5 - half_w).abs() - (half_w - radius), (y as f32 + 0.5 - half_h).abs() - (half_h - radius));
            let distance = (px.max(0.0).powi(2) + py.max(0.0).powi(2)).sqrt() + px.max(py).min(0.0) - radius;

            mask.data[y * width + x] = (0.5 - distance).clamp(0.0, 1.0);
        }
    }

    mask
}

/// 文字片段在 `width x height` 的成片里的样子：透明底的图片，大小含背景条与描边的留白；内容为空时为 `None`
pub fn render(fonts: &mut FontBook, text: &str, style: &TextStyle, width: u32, height: u32) -> Result<Option<RgbaImage>, ExportError> {
    render_shown(fonts, text, style, width, height, usize::MAX)
}

/// 同 `render`，只画出前 `shown` 个字，排版与图片大小按全部文字
pub fn render_shown(
    fonts: &mut FontBook,
    text: &str,
    style: &TextStyle,
    width: u32,
    height: u32,
    shown: usize,
) -> Result<Option<RgbaImage>, ExportError> {
    if text.trim().is_empty() {
        return Ok(None);
    }

    let chain = fonts.chain(style);

    if chain.is_empty() {
        return Err(ExportError::Unsupported("no usable system font for text".into()));
    }

    let pixels = (style.size as f32 * height as f32).max(4.0);
    let face = Face { fonts: &chain, pixels };
    let lines = wrap(&face, text, pixels.max(style.width as f32 * width as f32));
    let widths: Vec<f32> = lines.iter().map(|line| face.width(line)).collect();
    let stroke = style.stroke.unwrap_or(0.0) as f32;
    let shadow = style.shadow == Some(true);
    let padding = if style.background.is_some() { pixels * 0.4 } else { pixels * (stroke + if shadow { 0.2 } else { 0.0 }) + 2.0 }.ceil();
    let line_height = pixels * style.line_height as f32;
    let canvas_w = (widths.iter().copied().fold(1.0, f32::max) + padding * 2.0).ceil() as usize;
    let canvas_h = (lines.len() as f32 * line_height + padding * 2.0).ceil() as usize;
    let inner = canvas_w as f32 - padding * 2.0;

    // 文字的覆盖度：每行按对齐方式定起点，基线取行中线下移 em 方块的半高差（与画布 `middle` 基线一致）
    let mut fill = Mask::new(canvas_w, canvas_h);
    let primary = &chain[0];
    let scaled = primary.as_scaled(face.scale(primary));
    let middle = (scaled.ascent() + scaled.descent()) / 2.0;
    let mut budget = shown;

    for (index, line) in lines.iter().enumerate() {
        let left = padding
            + match style.align.as_str() {
                "left" => 0.0,
                "right" => inner - widths[index],
                _ => (inner - widths[index]) / 2.0,
            };
        let baseline = padding + line_height * (index as f32 + 0.5) + middle;
        let mut cursor = left;

        let visible = budget;

        budget = budget.saturating_sub(line.chars().count());

        for ch in line.chars().take(visible) {
            let (font_index, id) = face.pick(ch);
            let font = &chain[font_index];
            let scale = face.scale(font);
            let glyph = id.with_scale_and_position(scale, point(cursor, baseline));

            cursor += font.as_scaled(scale).h_advance(id);

            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let bounds = outline.px_bounds();

            outline.draw(|x, y, coverage| {
                let (px, py) = (bounds.min.x as i32 + x as i32, bounds.min.y as i32 + y as i32);

                if px >= 0 && py >= 0 && (px as usize) < canvas_w && (py as usize) < canvas_h {
                    let cell = &mut fill.data[py as usize * canvas_w + px as usize];

                    *cell = (*cell + coverage).min(1.0);
                }
            });
        }
    }

    let mut canvas = Canvas { width: canvas_w, data: vec![[0.0; 4]; canvas_w * canvas_h] };

    if let Some(background) = &style.background {
        canvas.paint(
            &rounded_rect(canvas_w, canvas_h, pixels * 0.3),
            parse_color(background, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }),
            1.0,
        );
    }

    let outline = (stroke > 0.0).then(|| fill.dilate(stroke * pixels));

    // 阴影跟随最外层的形状（有描边时是描边），不透明度 0.45，模糊半径为字号的 0.15 倍（高斯的标准差取一半），下移字号的 0.05 倍
    if shadow {
        canvas.paint(&outline.as_ref().unwrap_or(&fill).shadow(pixels * 0.15 / 2.0, (pixels * 0.05).round() as i32), BLACK, 0.45);
    }

    if let Some(outline) = &outline {
        canvas.paint(outline, parse_color(style.stroke_color.as_deref().unwrap_or("#000000"), BLACK), 1.0);
    }

    canvas.paint(&fill, parse_color(&style.color, WHITE), 1.0);

    let mut bytes = Vec::with_capacity(canvas.data.len() * 4);

    for [r, g, b, a] in &canvas.data {
        let to_byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;

        if *a <= 0.0 {
            bytes.extend([0, 0, 0, 0]);
        } else {
            bytes.extend([to_byte(r / a), to_byte(g / a), to_byte(b / a), to_byte(*a)]);
        }
    }

    Ok(RgbaImage::from_raw(canvas.width as u32, canvas_h as u32, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> TextStyle {
        TextStyle {
            font: "sans".into(),
            size: 0.05,
            weight: 700,
            italic: None,
            color: "#ffffff".into(),
            stroke: Some(0.1),
            stroke_color: Some("#000000".into()),
            shadow: Some(true),
            background: None,
            align: "center".into(),
            line_height: 1.25,
            width: 0.5,
        }
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff", BLACK).r, 1.0);
        assert!((parse_color("#00000080", WHITE).a - 0.5).abs() < 0.01);
        assert!((parse_color("rgba(255, 0, 0, 0.45)", WHITE).a - 0.45).abs() < 1e-6);
        assert_eq!(parse_color("nonsense", BLACK).r, 0.0);
    }

    /// 中日韩文字能画出来，窄文字框时换行成多行
    #[test]
    fn renders_cjk_and_wraps() {
        let mut fonts = FontBook::load();
        let Ok(Some(image)) = render(&mut fonts, "你好，ShotPoet 字幕换行测试，这是一段比较长的文字", &style(), 640, 360)
        else {
            return;
        };

        assert!(image.width() <= 640, "{}", image.width());
        assert!(image.height() > 18 * 2, "应换成多行：{}", image.height());
        assert!(image.pixels().any(|pixel| pixel.0[3] > 200), "没有画出文字");
        assert!(render(&mut fonts, "  ", &style(), 640, 360).unwrap().is_none());
    }
}
