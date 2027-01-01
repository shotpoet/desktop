//! 画布版式。节点坐标取画面左上角，名称行在画面上方

mod framed;

pub(super) use framed::{arrange_frames, frame_members, placement_order};
use std::collections::{HashMap, HashSet};

use serde_json::Value;

pub(super) type XY = (f32, f32);
pub(super) const HEAD: f32 = 32.;
pub(super) const ROOT_GAP: f32 = 240.;
const SPOT_X: f32 = 16.;
const SPOT_Y: f32 = HEAD + 48.;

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
    (n / 8. + 0.5).floor() * 8.
}

pub(super) fn output_ready(item: &Value) -> bool {
    item["deletedAt"].is_null()
        && item["status"] == "succeeded"
        && item["pending"] != true
        && item["id"].as_str().is_some_and(|id| !id.is_empty())
        && ["image", "video", "audio", "file"].iter().any(|field| item[*field].as_str().is_some_and(|s| !s.is_empty()))
}

/// 预览、连线与编辑工具共享显示结果和它在原始数组中的位置
fn displayed(node: &Value) -> (usize, &Value) {
    if node["kind"] == "asset" {
        return (0, &node["upload"]["output"]);
    }
    let all = array(&node["generation"]["outputs"]);
    let chosen = node["chosen"].as_u64().unwrap_or(0) as usize;
    if let Some(out) = all.get(chosen).filter(|out| output_ready(out)) {
        return (chosen, out);
    }
    all.iter()
        .enumerate()
        .find(|(_, item)| output_ready(item))
        .or_else(|| all.iter().enumerate().find(|(_, item)| item["deletedAt"].is_null()))
        .unwrap_or((0, &Value::Null))
}

pub(super) fn output_index(node: &Value) -> usize {
    displayed(node).0
}

pub(super) fn output(node: &Value) -> &Value {
    displayed(node).1
}

pub(super) fn output_seconds(item: &Value) -> Option<f64> {
    [&item["seconds"], &item["duration"]].into_iter().filter_map(Value::as_f64).find(|n| *n > 0.)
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
    if node["cut"].is_object() {
        return node["cut"]["cover"].as_str().filter(|s| s.starts_with("/api/"));
    }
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
        NodeSizes::new(&[]).rect(node)
    }
}

pub(super) fn ratio_value(ratio: &str) -> Option<f64> {
    let (w, h) = ratio.split_once(':')?;
    let (w, h) = (w.parse::<f64>().ok()?, h.parse::<f64>().ok()?);
    (w > 0. && h > 0. && w.is_finite() && h.is_finite()).then_some(w / h)
}

/// 画面按比例放进 622 x 350，竖幅为 350 x 622
pub(super) fn fit(aspect: f64) -> XY {
    let ratio = aspect.max(aspect.recip());
    let long = (350. * ratio).min(622.).round() as f32;
    let short = (622. / ratio).clamp(1., 350.).round() as f32;
    if aspect >= 1. { (long, short) } else { (short, long) }
}

/// 按从左到右、从上到下排序，中心落在同一行高度内的算作一行
pub(super) fn reading<T>(items: &mut [T], rect: impl Fn(&T) -> Rect) {
    items.sort_by(|a, b| {
        let (a, b) = (rect(a), rect(b));
        a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x))
    });
    let mut from = 0;
    while from < items.len() {
        let first = rect(&items[from]);
        let end = (from + 1..items.len())
            .find(|&i| {
                let r = rect(&items[i]);
                r.y + r.h / 2. > first.y + first.h
            })
            .unwrap_or(items.len());
        items[from..end].sort_by(|a, b| rect(a).x.total_cmp(&rect(b).x));
        from = end;
    }
}

fn own_aspect(node: &Value) -> Option<f64> {
    if let Some(ratio) = node["cut"]["ratio"].as_str() {
        return ratio_value(ratio);
    }
    if node["scene"].is_object() {
        return Some(node["scene"]["ratio"].as_str().and_then(ratio_value).unwrap_or(16. / 9.));
    }
    let out = output(node);
    if let Some(aspect) = out["aspect"].as_f64().filter(|n| *n > 0.) {
        return Some(aspect);
    }
    if let (Some(w), Some(h)) = (out["width"].as_f64(), out["height"].as_f64())
        && w > 0.
        && h > 0.
    {
        return Some(w / h);
    }
    let ratio = if node["kind"] == "draft" {
        node["draft"]["ratio"].as_str()
    } else {
        node["generation"]["ratio"].as_str().or_else(|| node["upload"]["generation"]["ratio"].as_str())
    };
    match ratio {
        Some("auto") => None,
        _ => Some(ratio.and_then(ratio_value).unwrap_or(1.)),
    }
}

fn aspect_input(node: &Value) -> Option<&str> {
    let payload = if node["kind"] == "draft" { &node["draft"] } else { &node["generation"] };
    let editing = payload["videoEdit"].is_object();
    let input = array(&node["inputs"])
        .iter()
        .find(|v| if editing { v["role"] == "video" } else { !matches!(v["role"].as_str(), Some("video" | "audio" | "prompt")) })?;
    input["node"].as_str().filter(|&s| s != key(node))
}

/// 自动比例沿首张图片或编辑原片查找，跨过画框和隐藏编组。缓存只在本次布局内使用
pub(super) struct NodeSizes<'a> {
    all: &'a [Value],
    sources: Option<HashMap<&'a str, &'a Value>>,
    aspects: HashMap<&'a str, f64>,
}

impl<'a> NodeSizes<'a> {
    pub(super) fn new(all: &'a [Value]) -> Self {
        Self { all, sources: None, aspects: HashMap::new() }
    }

    fn aspect(&mut self, mut node: &'a Value) -> f64 {
        let mut path = Vec::new();
        let aspect = loop {
            if let Some(&aspect) = self.aspects.get(key(node)) {
                break aspect;
            }
            if let Some(aspect) = own_aspect(node) {
                break aspect;
            }
            let source = aspect_input(node)
                .and_then(|id| self.sources.get_or_insert_with(|| self.all.iter().map(|n| (key(n), n)).collect()).get(id).copied());
            let Some(source) = source.filter(|_| path.len() < self.all.len()) else {
                break if media(node) == "video" { 16. / 9. } else { 1. };
            };
            path.push(key(node));
            node = source;
        };
        for id in path {
            self.aspects.insert(id, aspect);
        }
        aspect
    }

    pub(super) fn rect(&mut self, node: &'a Value) -> Rect {
        let x = num(&node["x"]);
        let y = num(&node["y"]);
        let kind = media(node);
        let (w, h) = match kind {
            "text" | "script" if node["width"].is_number() && node["height"].is_number() => (num(&node["width"]), num(&node["height"])),
            "script" if node["script"].is_object() || prompt(node).trim().is_empty() => (360., 352.),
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
            _ => fit(self.aspect(node)),
        };
        Rect { x, y, w, h }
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

/// 从原点每次下移 40，越过占用区后再吸附到网格
pub(super) fn free_spot(r: Rect, occupied: impl Iterator<Item = Rect>) -> Rect {
    let mut column: Vec<_> = occupied.filter(|v| v.x < r.x + r.w + SPOT_X && v.x + v.w + SPOT_X > r.x).collect();
    column.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut y = r.y;
    for v in column {
        if v.y >= y + r.h + SPOT_Y {
            break;
        }
        let bottom = v.y + v.h + SPOT_Y;
        if bottom > y {
            y = r.y + ((bottom - r.y) / 40.).ceil() * 40.;
        }
    }
    Rect { x: snap(r.x), y: snap(y), ..r }
}

/// 旧版节点宽 220。按原坐标从上到下、从左到右处理，仅移动与其他节点或名称行重叠的节点
pub(super) fn upgrade(nodes: &mut [Value], ratio: f64) {
    let mut sizes = NodeSizes::new(nodes);
    let mut boxes: Vec<_> = nodes.iter().enumerate().filter(|(_, n)| positioned(n)).map(|(i, n)| (i, sizes.rect(n))).collect();
    boxes.sort_by(|(a, _), (b, _)| {
        let compare = |field: &str| nodes[*a][field].as_f64().unwrap_or_default().total_cmp(&nodes[*b][field].as_f64().unwrap_or_default());
        compare("y").then_with(|| compare("x"))
    });
    let scaled = |value: &Value| (((value.as_f64().unwrap_or_default() * ratio / 8.) + 0.5).floor() * 8.) as f32;
    let mut occupied = Vec::<Rect>::with_capacity(boxes.len());
    for (i, mut r) in boxes {
        let node = &mut nodes[i];
        r.x = scaled(&node["x"]);
        r.y = scaled(&node["y"]);
        let with_titles = Rect { y: r.y - HEAD, h: r.h + 2. * HEAD, ..r };
        if occupied.iter().any(|other| other.overlaps(with_titles)) {
            r = free_spot(r, occupied.iter().copied());
        }
        node["x"] = r.x.into();
        node["y"] = r.y.into();
        occupied.push(r);
    }
}

/// 先按主输入构建树，计算每列最大宽度与各子树高度，再将父节点和子树垂直居中
pub(super) fn arrange(all: &[Value], nodes: &[&Value], free_center: Option<XY>) -> HashMap<String, Rect> {
    let mut sizes = NodeSizes::new(all);
    let mut rects: HashMap<_, _> = nodes.iter().map(|n| (key(n).to_owned(), sizes.rect(n))).collect();
    if free_center.is_some() && nodes.iter().all(|n| positioned(n)) {
        return rects;
    }
    let parents = visible_parents(all, nodes);
    let forest = Forest::new(nodes.iter().map(|n| key(n)), &parents);
    if let Some(center) = free_center {
        let Forest { roots, children } = forest;
        let mut placed: Vec<_> =
            all.iter().filter(|n| positioned(n)).map(|n| rects.get(key(n)).copied().unwrap_or_else(|| sizes.rect(n))).collect();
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
    forest.layout(rects, ROOT_GAP)
}

type Boxes = HashMap<String, Rect>;

/// 复制和切换自由布局使用所有节点、所有画框展开时的位置
pub(super) fn unfolded(nodes: &[Value], frames: &[Value]) -> (Boxes, Boxes) {
    let mut all: Vec<_> = nodes.iter().collect();
    all.sort_by_key(|n| (n["order"].as_i64(), n["createdAt"].as_i64(), key(n)));
    arrange_frames(nodes, &all, frames, true)
}

/// 连同名称行保留水平和纵向间距，从指定偏移量开始寻找整组选区的最小下移量
pub(super) fn clear_shift(occupied: &[Rect], group: impl Iterator<Item = Rect>, initial: f32) -> f32 {
    let mut blocked = Vec::new();
    for item in group {
        for other in occupied {
            if item.x < other.x + other.w + SPOT_X && item.x + item.w + SPOT_X > other.x {
                blocked.push((other.y - item.y - item.h - SPOT_Y, other.y + other.h + SPOT_Y - item.y));
            }
        }
    }
    blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    blocked.into_iter().fold(initial, |shift, (from, to)| if shift > from && shift < to { to } else { shift })
}

/// 按主来源找出选区涉及的可见树，各自保留根节点的位置，再按从上到下的顺序避开其他节点
pub(super) fn tidy_trees<'a>(
    all: &'a [Value],
    visible: &[&'a Value],
    shown: &Boxes,
    selection: Option<&[String]>,
    fixed: &HashSet<&str>,
    mut occupied: Vec<Rect>,
) -> HashMap<&'a str, (f64, f64)> {
    let parents = visible_parents(all, visible);
    let forest = Forest::new(visible.iter().map(|n| key(n)), &parents);
    let mut positions = HashMap::new();
    let mut rects = shown.clone();
    let nodes: HashMap<_, _> = visible.iter().map(|&n| (key(n), n)).collect();
    if !nodes.keys().all(|id| shown.contains_key(*id)) {
        return positions;
    }
    // 顶边重合时，先选中的树保留原位。选择同一棵树的多个分支只整理一次
    let mut selected_roots = vec![];
    let roots = if let Some(selection) = selection {
        let mut paths = HashSet::new();
        for member in selection {
            let Some((&start, _)) = nodes.get_key_value(member.as_str()) else { continue };
            let mut id = start;
            while paths.insert(id) {
                let Some(&parent) = parents.get(id) else {
                    selected_roots.push(id);
                    break;
                };
                id = parent;
            }
        }
        &selected_roots
    } else {
        &forest.roots
    };
    let mut trees = Vec::new();
    let mut anchors = Vec::new();
    for &id in roots {
        let tree = forest.place(&[id], &mut rects, 0.);
        let origin = rects[id];
        let x = nodes[id]["x"].as_f64().unwrap_or_else(|| f64::from(shown[id].x));
        let y = nodes[id]["y"].as_f64().unwrap_or_else(|| f64::from(shown[id].y));
        let mut top = f32::INFINITY;
        let mut moving = Vec::new();
        for (node, _) in tree {
            let r = rects[node];
            if fixed.contains(node) {
                if let Some(position) = nodes[node]["x"].as_f64().zip(nodes[node]["y"].as_f64()) {
                    anchors.push((node, position));
                }
                continue;
            }
            let (left, y) = if node == id {
                (x, y)
            } else {
                ((x + f64::from(r.x - origin.x) + 0.5).floor(), (y + f64::from(r.y - origin.y) + 0.5).floor())
            };
            top = top.min(y as f32);
            positions.insert(node, (left, y));
            moving.push((node, Rect { x: left as f32, y: y as f32, ..r }));
        }
        if !moving.is_empty() {
            trees.push((top, moving));
        }
    }
    occupied.extend(shown.iter().filter_map(|(id, r)| (!positions.contains_key(id.as_str())).then_some(*r)));
    trees.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, tree) in trees {
        let shift = clear_shift(&occupied, tree.iter().map(|(_, rect)| *rect), 0.).ceil();
        for (id, rect) in tree {
            if let Some(pos) = positions.get_mut(id) {
                pos.1 += f64::from(shift);
            }
            occupied.push(Rect { y: rect.y + shift, ..rect });
        }
    }
    // 不可移动的成员仍参与位置与归框校验
    positions.extend(anchors);
    positions
}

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

    fn preorder(&self) -> impl Iterator<Item = &'a str> {
        let mut stack: Vec<_> = self.roots.iter().rev().copied().collect();
        std::iter::from_fn(move || {
            let id = stack.pop()?;
            if let Some(children) = self.children.get(id) {
                stack.extend(children.iter().rev().copied());
            }
            Some(id)
        })
    }

    fn layout(self, mut rects: Boxes, gap: f32) -> Boxes {
        self.place(&self.roots, &mut rects, gap);
        rects
    }

    fn place(&self, roots: &[&'a str], rects: &mut Boxes, gap: f32) -> Vec<(&'a str, usize)> {
        let children = &self.children;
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
        for &root in roots {
            tops.insert(root, y);
            y += heights[root].0 + gap;
        }
        for &(id, d) in &order {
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
        order
    }
}
