//! 自动排版先排列框内节点，再把画框与未归框节点一起排列

use super::*;

pub(in crate::canvas) fn frame_members<'a>(all: &[&'a Value], visible: &[&'a Value], sizes: &mut NodeSizes<'a>) -> Boxes {
    let parents = parents_of(all.iter().copied(), visible);
    let positions = visible.iter().map(|n| (key(n).to_owned(), sizes.rect(n))).collect();
    Forest::new(visible.iter().map(|n| key(n)), &parents).layout(positions, 120.)
}

fn reaches(parents: &HashMap<&str, &str>, from: &str, to: &str) -> bool {
    let mut at = Some(from);
    for _ in 0..=parents.len() {
        let Some(current) = at else { return false };
        if current == to {
            return true;
        }
        at = parents.get(current).copied();
    }
    at.is_some()
}

struct FrameTree<'a> {
    forest: Forest<'a>,
    members: HashMap<&'a str, Vec<&'a Value>>,
    shown: HashSet<&'a str>,
    folded: HashSet<&'a str>,
}

fn frame_labels(frames: &[Value]) -> HashMap<&str, String> {
    frames.iter().map(|f| (key(f), format!("frame:{}", key(f)))).collect()
}

fn frame_tree<'a>(
    all: &'a [Value],
    visible: &[&'a Value],
    frames: &'a [Value],
    labels: &'a HashMap<&str, String>,
    expand: bool,
) -> FrameTree<'a> {
    let folded: HashSet<_> = frames.iter().filter(|f| !expand && f["collapsed"] == true).map(key).collect();
    let shown: HashSet<_> = visible.iter().map(|n| key(n)).collect();
    let mut ordered: Vec<_> = all.iter().collect();
    ordered.sort_by_key(|n| (n["order"].as_i64(), n["createdAt"].as_i64(), key(n)));
    let mut members: HashMap<_, Vec<_>> = HashMap::new();
    let mut units = vec![];
    let mut owners = HashMap::new();
    let mut ancestors = HashMap::new();
    for &n in &ordered {
        let id = key(n);
        let order = n["order"].as_i64().unwrap_or_default();
        let time = n["createdAt"].as_i64().unwrap_or_default();
        let frame = n["frame"].as_str().unwrap_or_default();
        if let Some(name) = labels.get(frame) {
            let own = members.entry(frame).or_default();
            if own.is_empty() {
                units.push((order, time, name.as_str()));
            }
            own.push(n);
            if shown.contains(id) || folded.contains(frame) {
                owners.insert(id, name.as_str());
            }
        } else if shown.contains(id) {
            units.push((order, time, id));
            owners.insert(id, id);
        }
        if let Some(p) = parent(n) {
            ancestors.insert(id, p);
        }
    }
    // 跳过隐藏的上游节点。折叠框仍作为下游节点的来源参与排版
    let above = |id: &str| {
        let mut at = ancestors.get(id)?;
        for _ in 0..ancestors.len() {
            if let Some(&owner) = owners.get(at) {
                return Some(owner);
            }
            at = ancestors.get(at)?;
        }
        None
    };
    let mut parents = HashMap::new();
    for n in visible {
        let id = key(n);
        if owners.get(id) == Some(&id)
            && let Some(p) = above(id)
            && !reaches(&parents, p, id)
        {
            parents.insert(id, p);
        }
    }
    for frame in frames {
        let id = key(frame);
        let name = labels[id].as_str();
        let own = members.get(id).map(Vec::as_slice).unwrap_or_default();
        if own.is_empty() {
            units.push((i64::MAX, 0, name));
        }
        // 多个成员可以来自不同的框，取第一条不会形成环的上游连线
        if let Some(p) = own.iter().filter_map(|n| above(key(n))).find(|&p| !reaches(&parents, p, name)) {
            parents.insert(name, p);
        }
    }
    units.sort_unstable();
    let forest = Forest::new(units.into_iter().map(|(_, _, id)| id), &parents);
    FrameTree { forest, members, shown, folded }
}

// 排版先按深度优先顺序放置框外节点，再按画框顺序放置各框成员
pub(in crate::canvas) fn placement_order(all: &[Value], visible: &[&Value], frames: &[Value]) -> Vec<String> {
    if frames.is_empty() {
        let parents = visible_parents(all, visible);
        return Forest::new(visible.iter().map(|n| key(n)), &parents).preorder().map(str::to_owned).collect();
    }
    let labels = frame_labels(frames);
    let FrameTree { forest, members, shown, .. } = frame_tree(all, visible, frames, &labels, false);
    let mut order: Vec<_> = forest.preorder().filter(|id| shown.contains(id)).map(str::to_owned).collect();
    for frame in frames {
        let Some(own) = members.get(key(frame)) else { continue };
        let visible: Vec<_> = own.iter().copied().filter(|n| shown.contains(key(n))).collect();
        let parents = parents_of(own.iter().copied(), &visible);
        order.extend(Forest::new(visible.into_iter().map(key), &parents).preorder().map(str::to_owned));
    }
    order
}

pub(in crate::canvas) fn arrange_frames(all: &[Value], visible: &[&Value], frames: &[Value], expand: bool) -> (Boxes, Boxes) {
    if frames.is_empty() {
        return (arrange(all, visible, None), Boxes::new());
    }
    let labels = frame_labels(frames);
    let FrameTree { forest, members, shown, folded } = frame_tree(all, visible, frames, &labels, expand);
    let mut node_sizes = NodeSizes::new(all);
    let mut sizes: Boxes = visible
        .iter()
        .filter(|n| n["frame"].as_str().is_none_or(|f| !labels.contains_key(f)))
        .map(|n| (key(n).to_owned(), node_sizes.rect(n)))
        .collect();
    let mut inner = HashMap::new();
    for frame in frames {
        let id = key(frame);
        let name = labels[id].as_str();
        let own = members.get(id).map(Vec::as_slice).unwrap_or_default();
        let visible: Vec<_> = own.iter().copied().filter(|n| shown.contains(key(n))).collect();
        let placed = frame_members(own, &visible, &mut node_sizes);
        let size = placed.values().copied().reduce(Rect::union).map(Rect::around).unwrap_or(Rect {
            w: 350.,
            h: if folded.contains(id) { 96. } else { 200. },
            ..Default::default()
        });
        inner.insert(id, placed);
        sizes.insert(name.to_owned(), size);
    }
    let mut positions = forest.layout(sizes, ROOT_GAP);
    let mut rects = Boxes::new();
    for (id, items) in inner {
        let Some(area) = positions.remove(&labels[id]) else { continue };
        rects.insert(id.to_owned(), area);
        for (key, mut r) in items {
            r.x += area.x + 32.;
            r.y += area.y + 32.;
            positions.insert(key, r);
        }
    }
    (positions, rects)
}
