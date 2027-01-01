//! 节点连线、隐藏路径与输入标签。曲线、命中区和卡片共用屏幕坐标

use super::*;
mod cutter;
mod drawing;
pub(super) use cutter::{Cutter, Wire};
pub(super) use drawing::{Aim, Returning};

type Curve = [XY; 4];

fn sample([a, c, d, b]: Curve, t: f32) -> XY {
    let u = 1. - t;
    let f = |a, c, d, b| u * u * u * a + 3. * u * u * t * c + 3. * u * t * t * d + t * t * t * b;
    (f(a.0, c.0, d.0, b.0), f(a.1, c.1, d.1, b.1))
}

fn port(r: Rect, left: bool) -> XY {
    (if left { r.x } else { r.x + r.w }, r.y + r.h * 0.5)
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    /// 来源为文字的连线
    Faint,
    Plain,
    /// 跟随指针的预览线
    Ink,
    Accent,
}

pub(super) struct Line {
    start: Curve,
    end: Option<Curve>,
    tone: Tone,
    dashed: bool,
    highlight: bool,
    /// 来源已有新版本
    stale: bool,
    opacity: f32,
    wire: Option<Wire>,
}

impl Line {
    fn new(a: XY, b: XY, dir: f32, scale: f32, tone: Tone, dashed: bool) -> Self {
        let bend = dir * (100. * scale).max((a.0 - b.0).abs() * 0.5);
        Self {
            start: [a, (a.0 + bend, a.1), (b.0 - bend, b.1), b],
            end: None,
            tone,
            dashed,
            highlight: false,
            stale: false,
            opacity: 1.,
            wire: None,
        }
    }

    fn point(&self, t: f32) -> XY {
        if let Some(end) = self.end {
            if t >= 0.5 { sample(end, t * 2. - 1.) } else { sample(self.start, t * 2.) }
        } else {
            sample(self.start, t)
        }
    }

    fn separate(&mut self, dir: f32, scale: f32, twin: usize, grid: &Grid) {
        let [a, _, _, b] = self.start;
        let span = (b.0 - a.0) * dir;
        if span < 120. * scale {
            return;
        }
        let samples = (span / (60. * scale)).ceil().clamp(4., 64.) as usize;
        let obstacles = (1..samples).filter_map(|i| {
            let (x, y) = self.point(i as f32 / samples as f32);
            grid.at(x, y).iter().find(|rect| rect.contains((x, y)))
        });
        let mut nearest = (span, span);
        for r in obstacles {
            let (entry, exit) = if dir > 0. { (r.x - a.0, b.0 - r.x - r.w) } else { (a.0 - r.x - r.w, r.x - b.0) };
            if entry > 0. && exit > 0. {
                nearest.0 = nearest.0.min(entry);
                nearest.1 = nearest.1.min(exit);
            }
        }
        if nearest.0 == span && twin == 0 {
            return;
        }
        let reach = |gap: f32| dir * (gap.max(120. * scale) * 0.5).min(span * 0.25);
        let (from, to) = (a.0 + reach(nearest.0), b.0 - reach(nearest.1));
        let height = (120. + 60. * (twin / 2) as f32) * scale * (span / (300. * scale)).min(1.);
        let (top, bottom) = (a.1.min(b.1), a.1.max(b.1));
        let mid = (top + bottom) * 0.5;
        let base = if mid - top >= height * 2. {
            mid
        } else if twin % 2 == 1 {
            top
        } else {
            bottom
        };
        let y = if twin % 2 == 1 { base - height } else { base + height };
        let middle = ((a.0 + b.0) * 0.5, y);
        self.start = [a, (from, a.1), (from, y), middle];
        self.end = Some([middle, (to, y), (to, b.1), b]);
    }

    pub(super) fn paint(&self, origin: Point<Pixels>, p: Palette, window: &mut Window) {
        let at = |(x, y)| origin + point(px(x), px(y));
        let (color, stroke) = match self.tone {
            Tone::Faint => (p.disabled, 1.),
            Tone::Plain => (p.tertiary, 1.),
            Tone::Ink => (p.secondary, 2.),
            Tone::Accent => (p.accent, 2.),
        };
        let color = color.opacity(self.opacity);
        let [a, c, d, b] = self.start;
        let (left, right) = (a.0.min(b.0), a.0.max(b.0));
        let straight = self.end.is_none() && !self.dashed && a.1 == b.1 && (left..=right).contains(&c.0) && (left..=right).contains(&d.0);
        if straight {
            window.paint_quad(fill(Bounds::new(at((left, a.1 - stroke * 0.5)), size(px(right - left), px(stroke))), color));
            return;
        }
        let mut path = PathBuilder::stroke(px(stroke));
        if self.dashed {
            path = path.dash_array(&[px(6.), px(6.)]);
        }
        path.move_to(at(a));
        for [_, c, d, b] in std::iter::once(self.start).chain(self.end) {
            path.cubic_bezier_to(at(b), at(c), at(d));
        }
        if let Ok(line) = path.build() {
            window.paint_path(line, color);
        }
    }
}

// 标签从曲线中点向两端寻找空位。只索引视口内的卡片与已经放置的标签
struct Grid {
    cells: HashMap<(i32, i32), Vec<Rect>>,
    view: Rect,
}

impl Grid {
    fn cell(n: f32) -> i32 {
        (n / 128.).floor() as i32
    }

    fn insert(&mut self, r: Rect) {
        if !r.overlaps(self.view) {
            return;
        }
        for x in Self::cell(r.x.max(0.))..=Self::cell((r.x + r.w).min(self.view.w)) {
            for y in Self::cell(r.y.max(0.))..=Self::cell((r.y + r.h).min(self.view.h)) {
                self.cells.entry((x, y)).or_default().push(r);
            }
        }
    }

    fn at(&self, x: f32, y: f32) -> &[Rect] {
        self.cells.get(&(Self::cell(x), Self::cell(y))).map_or(&[], Vec::as_slice)
    }

    fn place(&mut self, path: &Line, w: f32) -> Option<Rect> {
        for i in 0..39 {
            let offset = ((i + 1) / 2) as f32 * 0.025;
            let (x, y) = path.point(if i % 2 == 0 { 0.5 - offset } else { 0.5 + offset });
            let r = Rect { x: x - w / 2., y: y - 11., w, h: 22. };
            if !r.overlaps(self.view) {
                continue;
            }
            let padded = Rect { x: r.x - 5., y: r.y - 4., w: r.w + 10., h: r.h + 8. };
            if [padded.x, padded.x + padded.w]
                .into_iter()
                .any(|x| [padded.y, padded.y + padded.h].into_iter().any(|y| self.at(x, y).iter().any(|a| a.overlaps(padded))))
            {
                continue;
            }
            self.insert(r);
            return Some(r);
        }
        None
    }
}

fn chain<'a>(parents: &HashMap<&'a str, &'a str>, selection: &'a [String]) -> HashSet<&'a str> {
    let mut lit = HashSet::new();
    if selection.is_empty() {
        return lit;
    }
    let mut children = HashMap::<_, Vec<_>>::new();
    for (&id, &parent) in parents {
        children.entry(parent).or_default().push(id);
    }
    let mut pending: Vec<_> = selection.iter().map(String::as_str).collect();
    while let Some(id) = pending.pop() {
        if lit.insert(id)
            && let Some(kids) = children.get(id)
        {
            pending.extend_from_slice(kids);
        }
    }
    for id in selection {
        let mut current = id.as_str();
        while let Some(parent) = parents.get(current) {
            if !lit.insert(*parent) {
                break;
            }
            current = parent;
        }
    }
    lit
}
impl Canvas {
    pub(super) fn edges(&self, preview: Option<Rect>, aim: Option<&Aim>, p: Palette, cx: &Context<Self>) -> (Vec<Line>, Vec<AnyElement>) {
        let screen = |r: Rect| {
            let (x, y) = self.screen(r.x, r.y);
            Rect { x, y, w: r.w * self.scale, h: r.h * self.scale }
        };
        let mut grid = Grid { cells: HashMap::new(), view: Rect { x: 0., y: 0., w: self.size.0, h: self.size.1 } };
        for node in &self.nodes {
            let Some(&rect) = self.boxes.get(key(node)) else { continue };
            let head = self.header_height(node, rect);
            let r = screen(rect);
            grid.insert(Rect { y: r.y - head, h: r.h + head, ..r });
        }
        let parents: HashMap<_, _> = self
            .nodes
            .iter()
            .filter_map(|n| {
                let source = self.edge_inputs(n).first()?["node"].as_str()?;
                (source != key(n)).then_some((key(n), source))
            })
            .collect();
        // 整组选中时不突出成员的连线
        let chosen = if self.frame_picked() { &[][..] } else { &self.selected };
        let lit = chain(&parents, chosen);
        let selected: HashSet<_> = chosen.iter().map(String::as_str).collect();
        let mut lines = vec![];
        let mut labels = vec![];
        for node in &self.nodes {
            let id = key(node);
            let Some(target) = self.boxes.get(id).copied().map(screen) else {
                continue;
            };
            let inputs = self.edge_inputs(node);
            let stale = if self.owner() { self.stale_sources(node) } else { vec![] };
            let mut counts = HashMap::new();
            for (index, input) in inputs.iter().enumerate() {
                let Some(mut source) = input["node"].as_str().filter(|&s| s != id) else { continue };
                let mut skipped = 0;
                if !self.boxes.contains_key(source) {
                    if index != 0 {
                        continue;
                    }
                    while !self.boxes.contains_key(source) {
                        skipped += 1;
                        let Some(&next) = parents.get(source) else { break };
                        if next == id || skipped > parents.len() {
                            break;
                        }
                        source = next;
                    }
                }
                let from = self.boxes.get(source).copied().map(screen);
                let left = !self.auto && from.is_some_and(|r| r.x + r.w / 2. > target.x + target.w / 2.);
                let b = port(target, !left);
                let a = from.map_or((b.0 - 72. * self.scale, b.1), |r| port(r, left));
                let margin = (140. * self.scale).max(48.);
                if a.0.max(b.0) + margin < 0.
                    || a.0.min(b.0) - margin > self.size.0
                    || a.1.max(b.1) + margin < 0.
                    || a.1.min(b.1) - margin > self.size.1
                {
                    continue;
                }
                let active = from.is_some() && if index == 0 { lit.contains(source) && lit.contains(id) } else { selected.contains(id) };
                if !self.tools.wires && !active && !selected.contains(source) && !selected.contains(id) {
                    continue;
                }
                let dir = if left { -1. } else { 1. };
                let faint = self.node(source).is_some_and(|node| matches!(media(node), "text" | "script"));
                let tone = match (active, faint) {
                    (true, _) => Tone::Accent,
                    (_, true) => Tone::Faint,
                    _ => Tone::Plain,
                };
                let mut line = Line::new(a, b, dir, self.scale, tone, skipped > 0);
                if skipped == 0 && stale.iter().any(|id| id == source) {
                    line.stale = true;
                    line.dashed = true;
                    line.tone = Tone::Accent;
                }
                if from.is_none() {
                    line.start = [a, a, b, b];
                } else {
                    let twin = counts.entry(source).or_insert(0);
                    line.separate(dir, self.scale, *twin, &grid);
                    *twin += 1;
                }
                self.mark_edge(&mut line, node, input);
                if skipped > 0 && self.scale >= 0.25 {
                    let label = format!("… {skipped}");
                    let w = label.chars().map(|c| if c.is_ascii() { 7. } else { 12. }).sum::<f32>() + 18.;
                    if let Some(rect) = grid.place(&line, w.clamp(38., 110.)) {
                        let badge = div()
                            .id(SharedString::from(format!("edge-{id}-{index}")))
                            .absolute()
                            .left(px(rect.x))
                            .top(px(rect.y))
                            .w(px(rect.w))
                            .h(px(rect.h))
                            .rounded_full()
                            .border_1()
                            .border_color(p.border)
                            .bg(p.surface)
                            .flex()
                            .items_center()
                            .justify_center()
                            .t_caption()
                            .text_color(p.secondary)
                            .child(label)
                            .tooltip(ui::tooltip::text(t_with("canvas.edges.skipped", &[("count", skipped.to_string())])));
                        labels.push(badge.into_any_element());
                    }
                }
                labels.extend(self.edge_pill(&line, index, p, cx));
                lines.push(line);
            }
        }
        lines.extend(self.drawn_wire(preview.map(screen), aim));
        labels.extend(self.aim_pill(lines.last(), aim, p));
        (lines, labels)
    }
}
