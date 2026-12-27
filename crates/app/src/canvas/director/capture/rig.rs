//! 用画面比例和世界坐标估算位移，把骨骼方向换算成人形的局部欧拉角

use super::super::render::{M, V, add, cross, dot, mul, sub, unit};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
pub(super) struct Landmark {
    pub image: [f32; 2],
    pub world: V,
    pub visible: bool,
}

pub(super) type Body = [Landmark; 33];
type Pose = BTreeMap<&'static str, [i32; 3]>;

pub(super) struct Key {
    pub pose: Pose,
    pub shift: V,
}

pub(super) struct Motion {
    pub seconds: u32,
    pub keys: Vec<Key>,
}

fn across(v: V, axis: V) -> V {
    sub(v, mul(axis, dot(v, axis)))
}

fn axes(x: V, y: V) -> M {
    let x = unit(across(x, y));
    [x, y, cross(x, y)]
}

fn limb(upper: V, lower: V, forward: V, sign: f32) -> M {
    let y = mul(upper, -1.);
    let bend = across(lower, y);
    let z = if dot(bend, bend).sqrt() > 0.12 { mul(unit(bend), sign) } else { unit(across(forward, y)) };
    [cross(y, z), y, z]
}

fn wrap(v: f32) -> f32 {
    (v + 180.).rem_euclid(360.) - 180.
}

fn angles(parent: M, child: M, before: Option<&[i32; 3]>) -> [i32; 3] {
    let at = |i: usize, j: usize| dot(parent[i], child[j]);
    let y = at(0, 2).clamp(-1., 1.).asin();
    let (x, z) =
        if at(0, 2).abs() < 0.9999 { ((-at(1, 2)).atan2(at(2, 2)), (-at(0, 1)).atan2(at(0, 0))) } else { (at(2, 1).atan2(at(1, 1)), 0.) };
    let direct = [x, y, z].map(|v| v.to_degrees().round() as i32);
    let Some(previous) = before else { return direct };
    let [x, y, z] = direct;
    let other = [x + 180, 180 - y, z + 180].map(|v| wrap(v as f32) as i32);
    let distance = |v: [i32; 3]| v.iter().zip(previous).map(|(a, b)| wrap((a - b) as f32).abs()).sum::<f32>();
    if distance(other) < distance(direct) { other } else { direct }
}

fn heading(frame: M) -> f32 {
    frame[2][0].atan2(frame[2][2]).to_degrees()
}

#[derive(Default)]
struct Walk {
    heading: f32,
    turn: f32,
    phase: f32,
    stride: f32,
}

fn pose(body: &Body, previous: &Pose, walk: Option<&Walk>) -> Pose {
    let point = |i: usize| {
        let [x, y, z] = body[i].world;
        [x, -y, -z]
    };
    let middle = |a, b| mul(add(point(a), point(b)), 0.5);
    let up = unit(sub(middle(11, 12), middle(23, 24)));
    let chest = axes(sub(point(11), point(12)), up);
    let face = |frame: M, share: f32| {
        let Some(walk) = walk.filter(|_| frame[1][1] >= 0.85) else { return frame };
        let error = wrap(walk.heading - heading(chest)).abs();
        let by = walk.turn * share * ((60. - error) / 30.).clamp(0., 1.);
        let delta = wrap(walk.heading - heading(frame)).clamp(-45., 45.) * by;
        let (s, c) = delta.to_radians().sin_cos();
        frame.map(|[x, y, z]| [x * c + z * s, y, z * c - x * s])
    };
    let hips = face(axes(sub(point(23), point(24)), up), 1.);
    let spine = face(chest, 0.5);
    let world = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let mut next = previous.clone();
    next.insert("hips", angles(world, hips, previous.get("hips")));
    next.insert("spine", angles(hips, spine, previous.get("spine")));
    if body[7].visible && body[8].visible {
        let head = axes(sub(point(7), point(8)), unit(sub(middle(7, 8), middle(11, 12))));
        next.insert("head", angles(spine, head, previous.get("head")));
    }
    for (first, upper_joint, lower_joint, parent, bend) in [
        (11, "shoulderL", "elbowL", spine, 1),
        (12, "shoulderR", "elbowR", spine, 1),
        (23, "hipL", "kneeL", hips, -1),
        (24, "hipR", "kneeR", hips, -1),
    ] {
        if [first, first + 2, first + 4].iter().all(|&i: &usize| body[i].visible) {
            let upper = unit(sub(point(first + 2), point(first)));
            let lower = unit(sub(point(first + 4), point(first + 2)));
            let frame = limb(upper, lower, parent[2], bend as f32);
            next.insert(upper_joint, angles(parent, frame, previous.get(upper_joint)));
            next.insert(lower_joint, [-bend * dot(upper, lower).clamp(-1., 1.).acos().to_degrees().round() as i32, 0, 0]);
        }
    }
    if let Some(walk) = walk
        && !(body[25].visible && body[27].visible || body[26].visible && body[28].visible)
    {
        for (hip, knee, sign) in [("hipL", "kneeL", 1.), ("hipR", "kneeR", -1.)] {
            let stride = sign * walk.phase.cos();
            next.insert(hip, [(walk.stride * (-4. - 22. * stride)).round() as i32, 0, 0]);
            next.insert(knee, [(walk.stride * (18. - 10. * stride)).round() as i32, 0, 0]);
        }
    }
    next
}

fn place(body: &Body, aspect: f32, focal: f32) -> [f32; 2] {
    let spans = [(11, 12), (23, 24), (11, 23), (12, 24), (11, 13), (13, 15), (12, 14), (14, 16), (23, 25), (25, 27), (24, 26), (26, 28)];
    let clear = |(a, b): (usize, usize)| body[a].visible && body[b].visible;
    let use_all = !spans.into_iter().any(clear);
    let (mut actual, mut projected) = (0., 0.);
    for (a, b) in spans.into_iter().filter(|&span| use_all || clear(span)) {
        let (a, b) = (body[a], body[b]);
        actual += (a.world[0] - b.world[0]).hypot(a.world[1] - b.world[1]);
        projected += ((a.image[0] - b.image[0]) * aspect).hypot(a.image[1] - b.image[1]);
    }
    let meters = if projected > 0. { actual / projected } else { actual };
    [(0.5 * (body[23].image[0] + body[24].image[0]) - 0.5) * aspect * meters, focal * meters]
}

pub(super) fn motion(frames: &[Option<Body>], span: f32, fov: f32, aspect: f32, follow: bool) -> Option<Motion> {
    let start = frames.iter().position(Option::is_some)?;
    if frames.iter().flatten().count() * 2 < frames.len() {
        return None;
    }
    let last = frames.len() - 1;
    let dt = (span / last.max(1) as f32).max(0.001);
    let focal = 0.5 / (fov.clamp(1., 179.) * 0.5).to_radians().tan();
    let mut current = place(frames[start].as_ref()?, aspect, focal);
    let places: Vec<_> = frames
        .iter()
        .map(|frame| {
            if let Some(body) = frame {
                current = place(body, aspect, focal);
            }
            current
        })
        .collect();
    let smooth: Vec<[f32; 2]> = (0..=last)
        .map(|i| {
            std::array::from_fn(|axis| {
                [1., 2., 3., 2., 1.].iter().enumerate().map(|(k, w)| places[(i + k).saturating_sub(2).min(last)][axis] * w).sum::<f32>()
                    / 9.
            })
        })
        .collect();
    let mut walk = Walk::default();
    let mut previous = Pose::new();
    let mut keys = Vec::with_capacity(frames.len());
    for (i, frame) in frames.iter().enumerate() {
        let velocity = |radius| {
            let (a, b) = (i.saturating_sub(radius), (i + radius).min(last));
            std::array::from_fn(|axis| (smooth[b][axis] - smooth[a][axis]) / (dt * (b - a).max(1) as f32))
        };
        let shift = if follow {
            let [x, z] = velocity(1);
            walk.heading = if x > 0. { 90. } else { -90. };
            walk.turn = if x.abs() > 2. * z.abs() { ((x.abs() - 0.25) / 0.25).clamp(0., 1.) } else { 0. };
            let [x, z] = velocity(2);
            let pace = x.hypot((z.abs() - 0.3).max(0.));
            if i > 0 {
                walk.phase += pace * dt * std::f32::consts::TAU / 1.35;
            }
            walk.stride = ((pace - 0.2) / 0.4).clamp(0., 1.);
            [smooth[i][0] - smooth[0][0], 0., smooth[0][1] - smooth[i][1]].map(|v| (100. * v).round() / 100.)
        } else {
            [0.; 3]
        };
        if let Some(body) = frame {
            previous = pose(body, &previous, follow.then_some(&walk));
        }
        keys.push(Key { pose: previous.clone(), shift });
    }
    for i in 0..start {
        keys[i].pose = keys[start].pose.clone();
    }
    Some(Motion { seconds: span.round().clamp(1., 15.) as u32, keys })
}
