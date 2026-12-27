//! 机位和人物共用同一段时长。机位首尾缓动，人物各步等分时长

use super::*;
use std::borrow::Cow;

pub(super) const MAX_STEPS: usize = 120;

pub(super) fn moving(scene: &Value) -> bool {
    array(&scene["items"]).iter().any(|item| !array(&item["steps"]).is_empty())
}

pub(super) fn playable(scene: &Value) -> bool {
    array(&active(scene)["keys"]).len() > 1 || moving(scene)
}

pub(super) fn step(item: &Value, index: usize) -> &Value {
    if index == 0 { item } else { array(&item["steps"]).get(index - 1).unwrap_or(item) }
}

pub(super) fn step_mut(item: &mut Value, index: usize) -> &mut Value {
    if index == 0 { item } else { &mut item["steps"][index - 1] }
}

impl Studio {
    pub(super) fn scrub(&mut self, pos: Point<Pixels>) {
        let Some(i) = self.item else { return };
        let bounds = self.action_bounds.get();
        let t = ((f32::from(pos.x - bounds.origin.x) - 7.) / (f32::from(bounds.size.width) - 14.).max(1.)).clamp(0., 1.);
        self.select_step((t * array(&self.scene["items"][i]["steps"]).len() as f32).round() as usize);
    }

    pub(super) fn select_step(&mut self, index: usize) {
        self.action = self.item.map_or(0, |i| index.min(array(&self.scene["items"][i]["steps"]).len()));
        self.playing = None;
    }

    pub(super) fn add_step(&mut self) {
        let Some(i) = self.item else { return };
        let item = &mut self.scene["items"][i];
        if item["kind"] != "figure" || array(&item["steps"]).len() >= MAX_STEPS {
            return;
        }
        let current = step(item, self.action);
        let mut next = json!({"position":current["position"],"rotation":current["rotation"]});
        if current["pose"].is_object() {
            next["pose"] = current["pose"].clone();
        }
        if !item["steps"].is_array() {
            item["steps"] = json!([]);
        }
        item["steps"].as_array_mut().unwrap().insert(self.action, next);
        self.action += 1;
    }

    pub(super) fn remove_step(&mut self) {
        if let Some(i) = self.item
            && self.action > 0
            && let Some(steps) = self.scene["items"][i]["steps"].as_array_mut()
            && self.action <= steps.len()
        {
            self.action -= 1;
            steps.remove(self.action);
        }
    }

    pub(super) fn still(&self) -> Frame {
        match (self.item, self.action) {
            (Some(i), n) if n > 0 => Frame::Step(i, n),
            _ => Frame::Start,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Frame {
    Start,
    Step(usize, usize),
    At(f32),
}

impl Frame {
    pub(super) fn item(self, i: usize, item: &Value) -> Cow<'_, Value> {
        let count = array(&item["steps"]).len();
        let (position, rotation, pose) = match self {
            Self::Step(index, n) if index == i => {
                let selected = step(item, n);
                (selected["position"].clone(), selected["rotation"].clone(), selected["pose"].clone())
            }
            Self::At(progress) if count > 0 => {
                let (indices, u) = segment(count, progress);
                let keys = indices.map(|index| step(item, index));
                let position = spline(keys.map(|k| vector(&k["position"])), u, false);
                let rotation = spline(keys.map(|k| vector(&k["rotation"])), u, true);
                let mut pose = json!({});
                for joint in scene::JOINTS {
                    if keys.iter().any(|k| k["pose"][joint].is_array()) {
                        pose[joint] = json!(spline(keys.map(|k| vector(&k["pose"][joint])), u, true));
                    }
                }
                (json!(position), json!(rotation), pose)
            }
            _ => return Cow::Borrowed(item),
        };
        Cow::Owned(json!({"kind":item["kind"], "color":item["color"], "scale":item["scale"],
            "position":position, "rotation":rotation, "pose":pose}))
    }
}

pub(super) fn camera_at(camera: &Value, progress: f32) -> Value {
    let keys = array(&camera["keys"]);
    if keys.len() < 2 {
        return keys.first().cloned().unwrap_or_default();
    }
    let t = progress.clamp(0., 1.);
    let (indices, u) = segment(keys.len() - 1, t * t * (3. - 2. * t));
    let curve = |field: &str| spline(indices.map(|index| vector(&keys[index][field])), u, false);
    json!({"position":curve("position"), "target":curve("target")})
}

pub(super) fn position_at(item: &Value, progress: f32) -> [f32; 3] {
    let (indices, u) = segment(array(&item["steps"]).len(), progress);
    spline(indices.map(|i| vector(&step(item, i)["position"])), u, false)
}

fn segment(last: usize, t: f32) -> ([usize; 4], f32) {
    let along = t.clamp(0., 1.) * last as f32;
    let i = (along as usize).min(last - 1);
    ([i.saturating_sub(1), i, i + 1, (i + 2).min(last)], along - i as f32)
}

fn spline(points: [[f32; 3]; 4], u: f32, angle: bool) -> [f32; 3] {
    std::array::from_fn(|axis| {
        let mut values = points.map(|point| point[axis]);
        if angle {
            for i in 1..values.len() {
                let previous = values[i - 1];
                values[i] = previous + (values[i] - previous + 180.).rem_euclid(360.) - 180.;
            }
        }
        let [a, b, c, d] = values;
        0.5 * (2. * b + (c - a) * u + (2. * a - 5. * b + 4. * c - d) * u * u + (3. * b - a - 3. * c + d) * u * u * u)
    })
}
