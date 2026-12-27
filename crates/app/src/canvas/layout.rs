//! 画布版式。节点坐标取画面左上角，名称行在画面上方

mod framed;

pub(super) use framed::{arrange_frames, frame_members};
use std::collections::{HashMap, HashSet};

use serde_json::Value;

pub(super) type XY = (f32, f32);
pub(super) const HEAD: f32 = 28.;

pub(super) fn num(value: &Value) -> f32 {
    value.as_f64().unwrap_or_default() as f32
}

pub(super) fn key(item: &Value) -> &str {
    item["key"].as_str().unwrap_or_default()
}

pub(super) fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn snap(n: f32) -> f32 {
    (n / 8.).round() * 8.
}

pub(super) fn output(node: &Value) -> &Value {
    if node["kind"] == "asset" {
        return &node["upload"]["output"];
    }
    let all = array(&node["generation"]["outputs"]);
    let ready = |item: &&Value| item["deletedAt"].is_null() && item["status"] == "succeeded";
    all.get(node["chosen"].as_u64().unwrap_or(0) as usize)
        .filter(ready)
        .or_else(|| all.iter().find(ready))
        .or_else(|| all.iter().find(|item| item["deletedAt"].is_null()))
        .unwrap_or(&Value::Null)
}

pub(super) fn media(node: &Value) -> &str {
    match node["kind"].as_str().unwrap_or_default() {
        "draft" => node["draft"]["kind"].as_str().unwrap_or("image"),
        "generation" => node["generation"]["kind"].as_str().unwrap_or("image"),
        "asset" => node["upload"]["kind"].as_str().or_else(|| output(node)["kind"].as_str()).unwrap_or("image"),
        kind => kind,
    }
}

pub(super) fn preview(node: &Value) -> Option<&str> {
    let out = output(node);
    out["image"].as_str().or_else(|| if media(node) == "image" { out["file"].as_str() } else { None }).filter(|s| s.starts_with("/api/"))
}

pub(super) fn prompt(node: &Value) -> String {
    if node["kind"] == "script" && node["script"].is_object() {
        return super::inspector::script::summary(&node["script"]);
    }
    if let Some(text) = node["text"].as_str() {
        return text.to_owned();
    }
    let payload = if node["kind"] == "draft" { &node["draft"] } else { &node["generation"] };
    array(&payload["prompt"]).iter().filter_map(|part| part["text"].as_str().or_else(|| part.as_str())).collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn between((x, y): XY, (u, v): XY) -> Self {
        Self { x: x.min(u), y: y.min(v), w: (u - x).abs(), h: (v - y).abs() }
    }

    pub fn union(self, other: Self) -> Self {
        Self::between(
            (self.x.min(other.x), self.y.min(other.y)),
            ((self.x + self.w).max(other.x + other.w), (self.y + self.h).max(other.y + other.h)),
        )
    }

    pub fn contains(&self, (x, y): XY) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.w && y <= self.y + self.h
    }

    pub fn overlaps(&self, other: Self) -> bool {
        self.x < other.x + other.w && self.y < other.y + other.h && self.x + self.w > other.x && self.y + self.h > other.y
    }

    pub fn around(self) -> Self {
        Self { x: self.x - 32., y: self.y - HEAD - 32., w: self.w + 64., h: self.h + 64. + HEAD }
    }

    pub fn from_node(node: &Value) -> Self {
        let x = num(&node["x"]);
        let y = num(&node["y"]);
        let kind = media(node);
        let (w, h) = match kind {
            "text" | "script" => {
                let lines: f32 = prompt(node)
                    .split('\n')
                    .map(|row| {
                        let units: f32 = row.chars().map(|c| if c > '\u{2e7f}' { 1. } else { 0.52 }).sum();
                        (units / 18.875).ceil().max(1.)
                    })
                    .sum();
                (350., (lines * 24. + 48.).clamp(350., 622.))
            }
            "audio" => (350., 160.),
            _ => {
                let out = output(node);
                let ratio = node["draft"]["ratio"]
                    .as_str()
                    .or_else(|| node["generation"]["ratio"].as_str())
                    .or_else(|| node["scene"]["ratio"].as_str());
                let ratio = ratio.and_then(|r| r.split_once(':')).and_then(|(a, b)| Some(a.parse::<f32>().ok()? / b.parse::<f32>().ok()?));
                let aspect = if num(&out["width"]) > 0. && num(&out["height"]) > 0. {
                    num(&out["width"]) / num(&out["height"])
                } else {
                    ratio.filter(|r| *r > 0.).unwrap_or(if kind == "video" { 16. / 9. } else { 1. })
                }
                .clamp(0.05, 20.);
                let w = (350. * aspect.max(1.)).min(622.).min(622. * aspect);
                (w.round(), (w / aspect).round())
            }
        };
        Self { x, y, w, h }
    }
}

pub(super) fn positioned(n: &Value) -> bool {
    n["x"].is_number() && n["y"].is_number()
}

pub(super) fn parent(node: &Value) -> Option<&str> {
    node["inputs"][0]["node"].as_str().filter(|&s| s != key(node))
}

pub(super) fn visible<'a>(
    nodes: &'a [Value],
    groups: &[Value],
    frames: &[Value],
    solo: Option<&str>,
    hide_ungrouped: bool,
) -> Vec<&'a Value> {
    let folded: HashSet<_> = frames.iter().filter(|f| f["collapsed"] == true).map(key).collect();
    let mut shown = HashMap::new();
    for group in groups {
        for id in array(&group["members"]).iter().filter_map(Value::as_str) {
            *shown.entry(id).or_insert(false) |= solo.map_or(group["hidden"] != true, |id| id == key(group));
        }
    }
    let mut visible: Vec<_> = nodes
        .iter()
        .filter(|n| {
            if n["frame"].as_str().is_some_and(|id| folded.contains(id)) {
                return false;
            }
            if n["kind"] == "draft" {
                return true;
            }
            if !shown.get(key(n)).copied().unwrap_or_else(|| solo.map_or(!hide_ungrouped, |id| id == "ungrouped")) {
                return false;
            }
            if n["kind"] == "asset" {
                return output(n)["deletedAt"].is_null();
            }
            let outputs = array(&n["generation"]["outputs"]);
            outputs.is_empty() || outputs.iter().any(|o| o["deletedAt"].is_null())
        })
        .collect();
    visible.sort_by_key(|n| (n["order"].as_i64(), n["createdAt"].as_i64(), key(n)));
    visible
}

/// 沿主输入查找最近的可见祖先，跳过折叠画框、隐藏编组与已删除的中间节点
pub(super) fn visible_parents<'a>(all: &'a [Value], visible: &[&'a Value]) -> HashMap<&'a str, &'a str> {
    parents_of(all, visible)
}

fn parents_of<'a>(all: impl IntoIterator<Item = &'a Value>, visible: &[&'a Value]) -> HashMap<&'a str, &'a str> {
    let hidden: HashMap<_, _> = all.into_iter().filter_map(|n| Some((key(n), parent(n)?))).collect();
    let shown: HashSet<_> = visible.iter().map(|n| key(n)).collect();
    let mut parents = HashMap::new();
    for node in visible {
        let id = key(node);
        let Some(mut next) = parent(node) else { continue };
        let mut seen = HashSet::new();
        while next != id {
            if shown.contains(next) {
                parents.insert(id, next);
                break;
            }
            if !seen.insert(next) {
                break;
            }
            let Some(&p) = hidden.get(next) else { break };
            next = p;
        }
    }
    parents
}

pub(super) fn free_spot(mut r: Rect, occupied: impl Iterator<Item = Rect>) -> Rect {
    r.x = snap(r.x);
    r.y = snap(r.y);
    clear_column(r, occupied, HEAD)
}

pub(super) fn clear_column(mut r: Rect, occupied: impl Iterator<Item = Rect>, head: f32) -> Rect {
    let mut column: Vec<_> = occupied.filter(|v| v.x < r.x + r.w + 16. && v.x + v.w + 16. > r.x).collect();
    column.sort_by(|a, b| a.y.total_cmp(&b.y));
    for v in column {
        if v.y >= r.y + r.h + head + 16. {
            break;
        }
        if v.y + v.h + head + 16. > r.y {
            r.y = ((v.y + v.h + head + 16.) / 8.).ceil() * 8.;
        }
    }
    r
}

/// 先按主输入构建树，计算每列最大宽度与各子树高度，再将父节点和子树垂直居中
pub(super) fn arrange(all: &[Value], nodes: &[&Value], free_center: Option<XY>) -> HashMap<String, Rect> {
    let mut rects: HashMap<_, _> = nodes.iter().map(|n| (key(n).to_owned(), Rect::from_node(n))).collect();
    if free_center.is_some() && nodes.iter().all(|n| positioned(n)) {
        return rects;
    }
    let parents = visible_parents(all, nodes);
    let forest = Forest::new(nodes.iter().map(|n| key(n)), &parents);
    if let Some(center) = free_center {
        let Forest { roots, children } = forest;
        let mut placed: Vec<_> =
            all.iter().filter(|n| positioned(n)).map(|n| rects.get(key(n)).copied().unwrap_or_else(|| Rect::from_node(n))).collect();
        let loose: HashSet<_> = nodes.iter().filter(|n| !positioned(n)).map(|n| key(n)).collect();
        let mut order = roots;
        let mut i = 0;
        while i < order.len() {
            let id = order[i];
            i += 1;
            if let Some(kids) = children.get(id) {
                order.extend_from_slice(kids);
            }
            if !loose.contains(id) {
                continue;
            }
            let r = rects[id];
            let (x, y) =
                parents.get(id).and_then(|p| rects.get(*p)).map_or((center.0 - r.w / 2., center.1 - r.h / 2.), |p| (p.x + p.w + 160., p.y));
            let r = free_spot(Rect { x, y, ..r }, placed.iter().copied());
            placed.push(r);
            rects.insert(id.to_owned(), r);
        }
        return rects;
    }
    forest.layout(rects, 240.)
}

type Boxes = HashMap<String, Rect>;

struct Forest<'a> {
    roots: Vec<&'a str>,
    children: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Forest<'a> {
    fn new(ids: impl IntoIterator<Item = &'a str>, parents: &HashMap<&'a str, &'a str>) -> Self {
        let mut roots = vec![];
        let mut children: HashMap<_, Vec<_>> = HashMap::new();
        for id in ids {
            if let Some(&p) = parents.get(id) {
                children.entry(p).or_default().push(id);
            } else {
                roots.push(id);
            }
        }
        Self { roots, children }
    }

    fn layout(self, mut rects: Boxes, gap: f32) -> Boxes {
        let Self { roots, children } = self;
        let mut widths: Vec<f32> = vec![];
        let mut order: Vec<_> = roots.iter().map(|&k| (k, 0usize)).collect();
        let mut i = 0;
        while i < order.len() {
            let (id, d) = order[i];
            if d == widths.len() {
                widths.push(0.)
            }
            widths[d] = widths[d].max(rects[id].w);
            if let Some(kids) = children.get(id) {
                order.extend(kids.iter().map(|&k| (k, d + 1)));
            }
            i += 1;
        }
        let mut x = 0.;
        for w in &mut widths {
            let left = x;
            x += *w + 160.;
            *w = left;
        }
        let mut heights: HashMap<&str, (f32, f32)> = HashMap::new();
        for &(id, _) in order.iter().rev() {
            let kids = children.get(id).map_or(0., |kids| kids.iter().map(|k| heights[k].0 + 72.).sum::<f32>() - 72.);
            heights.insert(id, ((rects[id].h + HEAD).max(kids), kids));
        }
        let mut tops = HashMap::new();
        let mut y = 0.;
        for root in roots {
            tops.insert(root, y);
            y += heights[root].0 + gap;
        }
        for (id, d) in order {
            let (total, kids) = heights[id];
            let top = tops[id];
            if let Some(r) = rects.get_mut(id) {
                r.x = widths[d];
                r.y = top + HEAD + (total - r.h - HEAD) * 0.5;
            }
            if let Some(keys) = children.get(id) {
                let mut child_top = top + (total - kids) * 0.5;
                for k in keys {
                    tops.insert(*k, child_top);
                    child_top += heights[k].0 + 72.;
                }
            }
        }
        rects
    }
}
