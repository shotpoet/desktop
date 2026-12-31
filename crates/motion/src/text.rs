//! 字形按系统字体回退并缓存归一化轮廓，测量和实际绘制共用字宽

use std::{collections::HashMap, sync::LazyLock};

use fontdb::{Database, Family, ID, Query, Style, Weight};
use tiny_skia::{Path, PathBuilder, Transform};
use ttf_parser::{Face, OutlineBuilder};

const SANS: &[&str] = &["Helvetica Neue", "Segoe UI", "Arial", "Noto Sans", "Liberation Sans", "DejaVu Sans"];
const SERIF: &[&str] = &["Times New Roman", "DejaVu Serif", "Songti SC", "Noto Serif CJK SC", "SimSun"];
const MONO: &[&str] = &["Menlo", "Consolas", "DejaVu Sans Mono", "Liberation Mono"];
const FALLBACK: &[&str] =
    &["PingFang SC", "Microsoft YaHei", "Hiragino Sans", "Noto Sans CJK SC", "Noto Sans SC", "Arial Unicode MS", "DejaVu Sans"];

/// `family` 是字体列表在 `Fonts::families` 中的序号
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Font {
    family: usize,
    weight: u16,
    italic: bool,
}

struct Outline(PathBuilder);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, -y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, -y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, -y1, x, -y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, -y1, x2, -y2, x, -y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

struct Glyph {
    advance: f32,
    path: Option<Path>,
}

#[derive(Default)]
pub(super) struct Fonts {
    database: Option<Database>,
    families: Vec<String>,
    faces: HashMap<Font, Vec<ID>>,
    cache: HashMap<(Font, char), Glyph>,
}

impl Font {
    /// 按列表顺序查找，字体名不区分大小写，找不到时使用无衬线字体
    fn faces(self, db: &Database, families: &str) -> Vec<ID> {
        let mut names = Vec::new();
        for name in families.split(',').map(|name| name.trim().trim_matches(['"', '\''])).take(16) {
            match name.to_ascii_lowercase().as_str() {
                "sans-serif" | "system-ui" | "ui-sans-serif" => names.extend(SANS),
                "serif" | "ui-serif" => names.extend(SERIF),
                "monospace" | "ui-monospace" => names.extend(MONO),
                _ => names.extend(
                    db.faces()
                        .flat_map(|face| &face.families)
                        .map(|(known, _)| known.as_str())
                        .find(|known| known.eq_ignore_ascii_case(name)),
                ),
            }
        }
        names
            .iter()
            .chain(SANS)
            .chain(FALLBACK)
            .filter_map(|name| {
                db.query(&Query {
                    families: &[Family::Name(name)],
                    weight: Weight(self.weight),
                    style: if self.italic { Style::Italic } else { Style::Normal },
                    ..Query::default()
                })
            })
            .chain(db.faces().next().map(|f| f.id))
            .collect()
    }
}

impl Fonts {
    fn parse(&mut self, style: &str) -> (Font, f32) {
        static SIZE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"([0-9.]+)px(?:\s*/\s*\S+)?(.*)").unwrap());
        let found = SIZE.captures(style);
        let size = found.as_ref().and_then(|c| c[1].parse::<f32>().ok()).unwrap_or(10.).clamp(0.1, 4096.);
        let families = found.as_ref().map_or("", |c| c.get(2).map_or("", |m| m.as_str())).trim();
        let weight = style
            .split_whitespace()
            .find_map(|part| if part == "bold" { Some(700) } else { part.parse::<u16>().ok().filter(|w| (100..=900).contains(w)) })
            .unwrap_or(400);
        let family = self.families.iter().position(|known| known == families).unwrap_or_else(|| {
            if self.families.len() >= 64 {
                self.families.clear();
                self.faces.clear();
                self.cache.clear();
            }
            self.families.push(families.to_owned());
            self.families.len() - 1
        });
        (Font { family, weight, italic: style.contains("italic") }, size)
    }

    fn glyph(&mut self, font: Font, ch: char) -> &Glyph {
        if self.cache.len() >= 3072 {
            self.cache.clear();
        }
        self.cache.entry((font, ch)).or_insert_with(|| {
            let database = self.database.get_or_insert_with(|| {
                let mut db = Database::new();
                db.load_system_fonts();
                db
            });
            let faces = self.faces.entry(font).or_insert_with(|| font.faces(database, &self.families[font.family]));
            for &id in faces.iter() {
                if let Some(Some(glyph)) = database.with_face_data(id, |bytes, index| {
                    let face = Face::parse(bytes, index).ok()?;
                    let glyph = face.glyph_index(ch)?;
                    let scale = 1. / f32::from(face.units_per_em());
                    let mut outline = Outline(PathBuilder::new());
                    face.outline_glyph(glyph, &mut outline);
                    let path = outline.0.finish().and_then(|p| p.transform(Transform::from_scale(scale, scale)));
                    Some(Glyph { advance: f32::from(face.glyph_hor_advance(glyph)?) * scale, path })
                }) {
                    return glyph;
                }
            }
            Glyph { advance: 0.5, path: None }
        })
    }

    pub(super) fn layout(&mut self, style: &str, text: &str, spacing: &str, draw: bool) -> (f32, f32, Option<Path>) {
        let (font, size) = self.parse(style);
        let spacing = spacing.trim();
        let spacing = match spacing.strip_suffix("em") {
            Some(em) => em.parse::<f32>().unwrap_or(0.) * size,
            None => spacing.strip_suffix("px").and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.),
        };
        let spacing = if spacing.is_finite() { spacing.clamp(-size, 8192.) } else { 0. };
        let mut path = PathBuilder::new();
        let mut width = 0.;
        for ch in text.chars().take(1024) {
            let glyph = self.glyph(font, if ch.is_whitespace() { ' ' } else { ch });
            if draw
                && let Some(p) = &glyph.path
                && let Some(p) = p.clone().transform(Transform::from_row(size, 0., 0., size, width, 0.))
            {
                path.push_path(&p);
            }
            width += glyph.advance * size + spacing;
        }
        (width, size, path.finish())
    }
}
