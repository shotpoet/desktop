//! 场景坐标以米为单位，角度用度，机位按关键帧取景

use super::*;

pub(super) const NAME_MAX: usize = 40;
pub(super) const RATIOS: [&str; 8] = ["21:9", "16:9", "3:2", "4:3", "1:1", "3:4", "2:3", "9:16"];
pub(super) const COLORS: [&str; 9] = ["#d9483b", "#3b78d9", "#e0b02c", "#3f9e5c", "#8a56c9", "#e07d2c", "#2fa9b5", "#d9629f", "#b9b4aa"];
pub(super) const JOINTS: [&str; 11] =
    ["head", "spine", "hips", "shoulderL", "elbowL", "shoulderR", "elbowR", "hipL", "kneeL", "hipR", "kneeR"];
pub(super) const POSES: [&str; 10] = ["stand", "walk", "run", "sit", "kneel", "crouch", "lie", "wave", "point", "fight"];
pub(super) const MOVES: [&str; 8] = ["push", "pull", "left", "right", "rise", "fall", "orbitLeft", "orbitRight"];

pub(super) fn pose(name: &str) -> Value {
    static TABLE: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| serde_json::from_str(include_str!("poses.json")).unwrap());
    TABLE[name].clone()
}

/// 没有列出的关节角度为零
pub(super) fn has_pose(pose: &Value, name: &str) -> bool {
    let preset = self::pose(name);
    JOINTS.iter().all(|&joint| vector(&pose[joint]) == vector(&preset[joint]))
}

pub(super) fn vector(v: &Value) -> [f32; 3] {
    [num(&v[0]), num(&v[1]), num(&v[2])]
}

pub(super) fn camera_index(scene: &Value) -> usize {
    array(&scene["cameras"]).iter().position(|v| v["id"] == scene["active"]).unwrap_or_default()
}

pub(super) fn aspect(scene: &Value) -> f32 {
    scene["ratio"]
        .as_str()
        .and_then(|v| v.split_once(':'))
        .and_then(|(w, h)| Some(w.parse::<f32>().ok()? / h.parse::<f32>().ok()?))
        .filter(|a| (0.3..=3.).contains(a))
        .unwrap_or(16. / 9.)
}

fn free_name(list: &[Value], base: &str) -> String {
    (1..).map(|n| format!("{base} {n}")).find(|s| list.iter().all(|i| i["name"] != *s)).unwrap()
}

pub(super) fn name_for(list: &[Value], kind: &str) -> String {
    free_name(list, &title(kind))
}

/// 复制时沿用原名并换成空闲的编号
pub(super) fn copy_name(list: &[Value], name: &str) -> String {
    let base = name.rsplit_once(' ').filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map_or(name, |(base, _)| base);
    free_name(list, base).chars().take(NAME_MAX).collect()
}

/// 名称清空时显示类型名
pub(super) fn item_name(item: &Value) -> String {
    match (item["name"].as_str().unwrap_or_default(), item["kind"].as_str().unwrap_or("box")) {
        ("", "figure") => title("figure"),
        ("", kind) => title(&format!("kinds.{kind}")),
        (name, _) => name.to_owned(),
    }
}

pub(super) fn add_object(scene: &mut Value, kind: &str) {
    let items = scene["items"].as_array_mut().unwrap();
    if items.len() >= 60 {
        return;
    }
    let figure = kind == "figure";
    let count = items.iter().filter(|i| (i["kind"] == "figure") == figure).count();
    let x = (count.div_ceil(2) as f32) * if count % 2 == 1 { 1. } else { -1. };
    let mut item = json!({"id":new_key(),"kind":kind,"rotation":[0,0,0]});
    if figure {
        item["name"] = json!(name_for(items, "figure"));
        item["color"] = json!(COLORS[..8].iter().find(|&&c| !items.iter().any(|i| i["color"] == c)).unwrap_or(&COLORS[count % 8]));
        item["position"] = json!([x * 0.9, 0, 0]);
        item["scale"] = json!([1.7, 1.7, 1.7]);
        item["pose"] = pose("stand");
    } else {
        item["name"] = json!(name_for(items, &format!("kinds.{kind}")));
        item["color"] = json!(COLORS[8]);
        item["position"] = json!([x * 1.4, 0, -1.6]);
        item["scale"] = json!([1, 1, 1]);
    }
    items.push(item);
}

pub(super) fn initial() -> Value {
    let camera = new_key();
    let mut scene = json!({"ratio":"16:9","items":[],"active":camera,
        "cameras":[{"id":camera,"name":name_for(&[],"camera"),"fov":35,"seconds":5,"keys":[{"position":[0,1.45,4.6],"target":[0,0.95,0]}]}]});
    add_object(&mut scene, "figure");
    scene
}

pub(super) fn orbit(key: &Value, yaw: f32, tilt: f32, scale: f32) -> Value {
    let [x, y, z] = vector(&key["position"]);
    let [a, b, c] = vector(&key["target"]);
    let (x, y, z) = (x - a, y - b, z - c);
    let distance = (scale * x.hypot(z).hypot(y)).clamp(0.15, 500.);
    let (sine, cos) = (x.atan2(z) + yaw).sin_cos();
    let (up, flat) = (y.atan2(x.hypot(z)) + tilt).clamp(-1.56, 1.56).sin_cos();
    let position = [a + distance * flat * sine, b + distance * up, c + distance * flat * cos].map(|v| v.clamp(-1000., 1000.));
    json!({"position":position,"target":key["target"]})
}

pub(super) fn move_keys(key: &Value, op: &str) -> Value {
    if matches!(op, "orbitLeft" | "orbitRight") {
        let direction = if op == "orbitLeft" { -1. } else { 1. };
        return Value::Array((0..=4).map(|i| orbit(key, (i as f32 * 18.).to_radians() * direction, 0., 1.)).collect());
    }
    let [x, y, z] = vector(&key["position"]);
    let [a, b, c] = vector(&key["target"]);
    let span = (x - a).hypot(z - c);
    let distance = span.hypot(y - b);
    let mut last = key.clone();
    match op {
        "push" | "pull" => last = orbit(key, 0., 0., if op == "push" { 0.5 } else { 1.7 }),
        "rise" => last["position"][1] = json!((y + distance * 0.55).min(1000.)),
        "fall" => last["position"][1] = json!((y - distance * 0.4).max(0.2)),
        _ => {
            let d = if op == "left" { -0.4 } else { 0.4 } * distance / span.max(0.001);
            for field in ["position", "target"] {
                let [u, v, w] = vector(&last[field]);
                last[field] = json!([(u + (z - c) * d).clamp(-1000., 1000.), v, (w - (x - a) * d).clamp(-1000., 1000.)]);
            }
        }
    }
    json!([key, last])
}
