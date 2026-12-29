//! 创建与移除画框时核对成员归属，撤销时保留每个成员原来的画框

use super::*;
use std::collections::BTreeMap;

#[derive(Clone)]
struct Member {
    frame: String,
    position: Option<(f64, f64)>,
}

fn position(node: &Value) -> Option<(f64, f64)> {
    let node = point_of(node);
    node["x"].as_f64().zip(node["y"].as_f64())
}

/// 拖动整框前核对全部成员，包括折叠或筛选后不可见的节点
#[derive(Clone)]
pub(in crate::canvas) struct DragGuard {
    frame: String,
    members: HashSet<String>,
    resize: Option<Resize>,
}

#[derive(Clone)]
struct Resize {
    area: Rect,
    changed: HashSet<String>,
    undo: bool,
}

impl DragGuard {
    pub(super) fn new(frame: &str, members: HashSet<String>, area: Option<Rect>, patches: &[Value]) -> Self {
        let resize = area.map(|area| Resize { area, changed: patches.iter().map(|n| key(n).to_owned()).collect(), undo: false });
        Self { frame: frame.to_owned(), members, resize }
    }

    pub(in crate::canvas) fn adjust(&mut self, offsets: &sync::Offsets<'_>) {
        if let Some(resize) = &mut self.resize
            && let Some(&[dx, dy, dw, dh]) = offsets.frames.get(self.frame.as_str())
        {
            resize.area.x += dx as f32;
            resize.area.y += dy as f32;
            resize.area.w += dw as f32;
            resize.area.h += dh as f32;
        }
    }

    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        if snapshot.board["mode"] != "free" {
            return false;
        }
        let nodes = &snapshot.content.nodes;
        let mut sizes = layout::NodeSizes::new(nodes);
        let mut members = 0;
        let mut changed = 0;
        let resize = self.resize.as_ref().filter(|resize| !resize.undo);
        for node in nodes {
            let frame = node["frame"].as_str().unwrap_or_default();
            let member = frame == self.frame;
            if member != self.members.contains(key(node)) {
                return false;
            }
            members += usize::from(member);
            // 缩放只处理中心跨过边界的节点。撤销按原归属恢复，不按旧边界重新归框
            if let Some(resize) = resize {
                let crossing = (member || frame.is_empty()) && layout::positioned(node) && belongs(resize.area, sizes.rect(node)) != member;
                if crossing != resize.changed.contains(key(node)) {
                    return false;
                }
                changed += usize::from(crossing);
            }
        }
        members == self.members.len() && resize.is_none_or(|resize| changed == resize.changed.len())
    }

    pub(in crate::canvas) fn reversed(&self) -> Self {
        let mut back = self.clone();
        if let Some(resize) = &mut back.resize {
            resize.undo = !resize.undo;
            for id in &resize.changed {
                if !back.members.remove(id) {
                    back.members.insert(id.clone());
                }
            }
        }
        back
    }
}

#[derive(Clone)]
pub(in crate::canvas) struct Guard {
    frame: Value,
    previous: BTreeMap<String, Member>,
    origins: Vec<Value>,
    creating: bool,
}

impl Guard {
    pub(in crate::canvas) fn adjust(&mut self, offsets: &sync::Offsets<'_>) {
        offsets.frame(&mut self.frame);
        for origin in &mut self.origins {
            offsets.frame(origin);
        }
        for (id, member) in &mut self.previous {
            if let Some((x, y)) = &mut member.position
                && let Some(&[dx, dy]) = offsets.nodes.get(id.as_str())
            {
                *x += dx;
                *y += dy;
            }
        }
    }

    pub(in crate::canvas) fn request(&self, path: String) -> (Method, String, Value) {
        if self.creating {
            let mut body = self.frame.clone();
            body["members"] = json!(self.previous.keys().collect::<Vec<_>>());
            (Method::POST, path, body)
        } else {
            (Method::DELETE, format!("{path}/{}", key(&self.frame)), Value::Null)
        }
    }

    pub(in crate::canvas) fn reversed(&self, reply: &Value) -> Self {
        let frame = if self.creating && key(reply) == key(&self.frame) { reply.clone() } else { self.frame.clone() };
        Self { frame, previous: self.previous.clone(), origins: self.origins.clone(), creating: !self.creating }
    }

    pub(in crate::canvas) fn matches(&self, content: &Content) -> bool {
        let id = key(&self.frame);
        let existing = content.frames.iter().find(|f| key(f) == id);
        if self.creating {
            if existing.is_some() {
                return false;
            }
        } else {
            let Some(current) = existing else { return false };
            if !same_geometry(current, &self.frame) || current["title"] != self.frame["title"] || current["color"] != self.frame["color"] {
                return false;
            }
        }
        let mut count = 0;
        for node in &content.nodes {
            let current = node["frame"].as_str().unwrap_or_default();
            if let Some(before) = self.previous.get(key(node)) {
                let expected = if self.creating { before.frame.as_str() } else { id };
                if current != expected || position(node) != before.position {
                    return false;
                }
                count += 1;
            } else if current == id {
                return false;
            }
        }
        // 成员移出和撤销归框都核对原框边界、锁定与折叠状态
        count == self.previous.len()
            && self
                .origins
                .iter()
                .all(|patch| content.frames.iter().any(|frame| key(frame) == key(patch) && same_geometry(frame, &patch["expect"])))
    }

    // 删除接口只解除归属。仅将仍未归属其他画框的节点移回原框
    pub(in crate::canvas) fn restore(&self) -> Option<Value> {
        if self.creating {
            return None;
        }
        let nodes: Vec<_> = self
            .previous
            .iter()
            .filter(|(_, old)| !old.frame.is_empty())
            .map(|(node, old)| {
                let mut patch = json!({"key":node,"frame":old.frame,"expectFrame":""});
                if let Some((x, y)) = old.position {
                    patch["expectPosition"] = json!({"x":x,"y":y});
                }
                patch
            })
            .collect();
        (!nodes.is_empty()).then(|| json!({"nodes":nodes,"frames":self.origins,"layoutVersion":LAYOUT_VERSION}))
    }
}

impl Canvas {
    // 指定中心时创建空画框，否则围住所选节点
    pub(in crate::canvas) fn create_frame(&mut self, center: Option<XY>, cx: &mut Context<Self>) {
        if !self.realtime() || self.read_only {
            return;
        }
        let mut previous = BTreeMap::new();
        let mut area: Option<Rect> = None;
        let members = if center.is_some() { &[][..] } else { self.selected.as_slice() };
        for id in members {
            let Some(node) = self.node(id).filter(|n| n["upload"]["output"]["pending"] != true) else { continue };
            let prior = self.pending_move(id).unwrap_or(node);
            previous.insert(id.clone(), Member { frame: frame_of(prior).to_owned(), position: position(prior) });
            if let Some(&r) = self.boxes.get(id) {
                area = Some(area.map_or(r, |old| old.union(r)));
            }
        }
        let rect = area.map(Rect::around).unwrap_or_else(|| {
            let (x, y) = center.unwrap_or_else(|| self.center());
            let (x, y) = self.world(x, y);
            Rect { x: x - 400., y: y - 280., w: 800., h: 560. }
        });
        let title = t_with("canvas.frames.defaultTitle", &[("number", (self.frames.len() + 1).to_string())]);
        let frame = json!({"key":new_key(),"title":title,"color":self.frames.len()%7,"collapsed":false,"locked":false,
            "x":snap(rect.x),"y":snap(rect.y),"w":rect.w.round(),"h":rect.h.round()});
        let homes = previous.values().map(|old| old.frame.as_str()).filter(|id| !id.is_empty()).collect();
        let origins = self.frame_checks(&homes);
        if origins.len() != homes.len() {
            return toast::error(cx, t("canvas.history.changed"));
        }
        self.flush_inspector(cx);
        self.send_frame(Guard { frame, previous, origins, creating: true }, cx);
    }

    pub(in crate::canvas) fn remove_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() {
            return;
        }
        let Some(frame) = self.frames.iter().find(|f| key(f) == id) else { return };
        let frame = self.current_frame(frame).into_owned();
        let previous = self
            .nodes
            .iter()
            .map(|n| self.pending_move(key(n)).unwrap_or(n))
            .filter(|n| frame_of(n) == id)
            .map(|n| (key(n).to_owned(), Member { frame: String::new(), position: position(n) }))
            .collect();
        self.flush_inspector(cx);
        self.send_frame(Guard { frame, previous, origins: Vec::new(), creating: false }, cx);
    }

    pub(in crate::canvas) fn frame_saved(&mut self, guard: &Guard, reply: &Value, normal: bool) {
        let id = key(&guard.frame);
        self.frames.retain(|f| key(f) != id);
        if guard.creating {
            self.frames.push(if key(reply) == id { reply.clone() } else { guard.frame.clone() });
            if normal {
                self.manage.created_frame = Some(id.to_owned());
            }
        }
        for node in &mut self.nodes {
            if let Some(previous) = guard.previous.get(key(node)) {
                node["frame"] = json!(if guard.creating { id } else { previous.frame.as_str() });
            }
        }
        if self.drag.is_none() {
            self.relayout();
        }
    }

    pub(in crate::canvas) fn edit_created_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let missing = |id: &str| !self.frames.iter().any(|frame| key(frame) == id);
        let menu_gone = self.panel == Some(Panel::Frame) && missing(&self.manage.frame);
        let editor_gone = matches!(&self.manage.rename, Some((Panel::Frame, id, _)) if missing(id));
        if menu_gone {
            self.panel = None;
            self.anchor = None;
        }
        if editor_gone
            && let Some((_, _, input)) = self.manage.rename.take()
            && input.read(cx).focus_handle(cx).is_focused(window)
        {
            self.focus.focus(window, cx);
        }
        if menu_gone || editor_gone {
            toast::error(cx, t("canvas.history.changed"));
        }
        if let Some(id) = self.manage.created_frame.take()
            && self.panel.is_none()
            && self.manage.rename.is_none()
            && !self.closing
            && !self.read_only
            && self.focus.is_focused(window)
            && let Some(frame) = self.frames.iter().find(|f| key(f) == id)
        {
            let name = frame["title"].as_str().unwrap_or_default().to_owned();
            self.start_rename(Panel::Frame, id, name, window, cx);
        }
    }
}
