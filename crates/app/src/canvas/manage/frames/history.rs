//! 创建与移除画框时核对成员归属，撤销时保留每个成员原来的画框

use super::*;
use std::collections::BTreeMap;

#[derive(Clone)]
struct Member {
    frame: String,
    position: Option<(f64, f64)>,
}

fn position(node: &Value) -> Option<(f64, f64)> {
    node["x"].as_f64().zip(node["y"].as_f64())
}

#[derive(Clone)]
pub(in crate::canvas) struct Guard {
    frame: Value,
    previous: BTreeMap<String, Member>,
    creating: bool,
}

impl Guard {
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
        Self { frame, previous: self.previous.clone(), creating: !self.creating }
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
            if ["x", "y", "w", "h"].iter().any(|&field| current[field].as_f64() != self.frame[field].as_f64())
                || ["title", "color", "collapsed", "locked"].iter().any(|&field| current[field] != self.frame[field])
            {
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
        count == self.previous.len()
            && self.previous.values().all(|old| old.frame.is_empty() || content.frames.iter().any(|f| key(f) == old.frame))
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
        (!nodes.is_empty()).then(|| json!({"nodes":nodes,"layoutVersion":LAYOUT_VERSION}))
    }
}

impl Canvas {
    pub(in crate::canvas) fn frame(&mut self, cx: &mut Context<Self>) {
        if !self.realtime() || self.read_only {
            return;
        }
        let mut previous = BTreeMap::new();
        let mut area: Option<Rect> = None;
        for id in &self.selected {
            let Some(node) = self.node(id).filter(|n| n["upload"]["output"]["pending"] != true) else { continue };
            previous.insert(id.clone(), Member { frame: node["frame"].as_str().unwrap_or_default().to_owned(), position: position(node) });
            if let Some(&r) = self.boxes.get(id) {
                area = Some(area.map_or(r, |old| old.union(r)));
            }
        }
        let rect = area.map(Rect::around).unwrap_or_else(|| {
            let (x, y) = self.center();
            let (x, y) = self.world(x, y);
            Rect { x: x - 400., y: y - 280., w: 800., h: 560. }
        });
        let title = t_with("canvas.frames.defaultTitle", &[("number", (self.frames.len() + 1).to_string())]);
        let frame = json!({"key":new_key(),"title":title,"color":self.frames.len()%7,"collapsed":false,"locked":false,
            "x":snap(rect.x),"y":snap(rect.y),"w":rect.w.round(),"h":rect.h.round()});
        self.flush_inspector(cx);
        self.send_frame(Guard { frame, previous, creating: true }, cx);
    }

    pub(in crate::canvas) fn remove_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() {
            return;
        }
        let Some(frame) = self.frames.iter().find(|f| key(f) == id).cloned() else { return };
        let previous = self
            .nodes
            .iter()
            .filter(|n| n["frame"] == id)
            .map(|n| (key(n).to_owned(), Member { frame: String::new(), position: position(n) }))
            .collect();
        self.flush_inspector(cx);
        self.send_frame(Guard { frame, previous, creating: false }, cx);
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
