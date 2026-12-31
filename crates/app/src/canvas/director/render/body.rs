//! 关节的局部旋转依次叠加，骨架标记使用 OpenPose 的 18 点顺序

use super::*;

pub(super) struct Bone {
    pub from: V,
    pub to: V,
    pub radius: f32,
    pub skin: bool,
    pub joint: &'static str,
}

pub(super) struct Figure {
    pub bones: Vec<Bone>,
    pub marks: [V; 18],
    pub joints: [(V, M); 11],
}

pub(super) fn compose(a: M, b: M) -> M {
    a.map(|row| std::array::from_fn(|j| row[0] * b[0][j] + row[1] * b[1][j] + row[2] * b[2][j]))
}

pub(super) fn figure(item: &Value) -> Figure {
    let joint = |name: &str| rotation(vec(&item["pose"][name]));
    let hips = joint("hips");
    let waist = transform(hips, [0., 0.06, 0.]);
    let spine = compose(hips, joint("spine"));
    let chest = |p| add(waist, transform(spine, p));
    let neck = chest([0., 0.25, 0.]);
    let head = compose(spine, joint("head"));
    let face = |p| add(neck, transform(head, p));
    let mut bones = Vec::with_capacity(19);
    let mut mark = [[0.; 3]; 18];
    let mut joints = [([0.; 3], hips); 11];
    joints[0] = (neck, head);
    joints[1] = (waist, spine);
    let mut bone = |from, to, radius, skin, joint| bones.push(Bone { from, to, radius, skin, joint });
    bone(transform(hips, [-0.045, 0., 0.]), transform(hips, [0.045, 0., 0.]), 0.062, false, "hips");
    for side in [-1., 0., 1.] {
        bone(chest([side * 0.036, 0.01, 0.]), chest([side * 0.05, 0.185, 0.]), if side == 0. { 0.061 } else { 0.056 }, false, "spine");
    }
    bone(chest([0., 0.2, 0.]), face([0., 0.05, 0.]), 0.026, true, "head");
    bone(face([0., 0.09, 0.]), face([0., 0.115, 0.004]), 0.062, true, "head");
    bone(face([0., 0.094, 0.062]), face([0., 0.088, 0.07]), 0.011, true, "head");
    mark[0] = face([0., 0.092, 0.075]);
    mark[1] = neck;
    for (i, sign) in [(0, -1.), (1, 1.)] {
        let arm = 5 - i * 2;
        let leg = 9 - i * 2;
        let names = super::super::scene::JOINTS;
        let shoulder = chest([sign * 0.105, 0.208, 0.]);
        let upper = compose(spine, joint(names[arm]));
        let elbow = add(shoulder, transform(upper, [0., -0.165, 0.]));
        let fore = compose(upper, joint(names[arm + 1]));
        let hand = |y| add(elbow, transform(fore, [0., y, 0.]));
        joints[arm] = (shoulder, upper);
        joints[arm + 1] = (elbow, fore);
        bone(shoulder, elbow, 0.03, false, names[arm]);
        bone(elbow, hand(-0.145), 0.025, false, names[arm + 1]);
        bone(hand(-0.17), hand(-0.2), 0.022, true, names[arm + 1]);

        let hip = transform(hips, [sign * 0.055, -0.02, 0.]);
        let thigh = compose(hips, joint(names[leg]));
        let knee = add(hip, transform(thigh, [0., -0.24, 0.]));
        let shin = compose(thigh, joint(names[leg + 1]));
        let ankle = add(knee, transform(shin, [0., -0.235, 0.]));
        let foot = |y, z| add(ankle, transform(shin, [0., y, z]));
        joints[leg] = (hip, thigh);
        joints[leg + 1] = (knee, shin);
        bone(hip, knee, 0.043, false, names[leg]);
        bone(knee, ankle, 0.033, false, names[leg + 1]);
        bone(foot(-0.016, -0.012), foot(-0.02, 0.085), 0.02, false, names[leg + 1]);

        mark[2 + 3 * i..5 + 3 * i].copy_from_slice(&[shoulder, elbow, hand(-0.145)]);
        mark[8 + 3 * i..11 + 3 * i].copy_from_slice(&[hip, knee, ankle]);
        mark[14 + i] = face([sign * 0.024, 0.112, 0.056]);
        mark[16 + i] = face([sign * 0.06, 0.1, 0.]);
    }
    let floor = bones.iter().map(|b| b.from[1].min(b.to[1]) - b.radius).fold(f32::INFINITY, f32::min);
    let scale = vec(&item["scale"])[1].max(0.001);
    let orient = rotation(vec(&item["rotation"]));
    let position = vec(&item["position"]);
    let place = |[x, y, z]: V| add(position, transform(orient, mul([x, y - floor, z], scale)));
    for b in &mut bones {
        b.from = place(b.from);
        b.to = place(b.to);
        b.radius *= scale;
    }
    Figure { bones, marks: mark.map(place), joints: joints.map(|(p, m)| (place(p), compose(orient, m))) }
}

pub(super) fn skeleton(target: &mut Pixmap, view: &View, figures: &[[V; 18]]) {
    use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Stroke, Transform};
    const LINKS: [(usize, usize); 17] = [
        (1, 2),
        (1, 5),
        (2, 3),
        (3, 4),
        (5, 6),
        (6, 7),
        (1, 8),
        (8, 9),
        (9, 10),
        (1, 11),
        (11, 12),
        (12, 13),
        (1, 0),
        (0, 14),
        (14, 16),
        (0, 15),
        (15, 17),
    ];
    const COLORS: [u32; 18] = [
        0xff0000, 0xff5500, 0xffaa00, 0xffff00, 0xaaff00, 0x55ff00, 0x00ff00, 0x00ff55, 0x00ffaa, 0x00ffff, 0x00aaff, 0x0055ff, 0x0000ff,
        0x5500ff, 0xaa00ff, 0xff00ff, 0xff00aa, 0xff0055,
    ];
    let radius = (view.width.min(view.height) / 130.).max(3.);
    let stroke = Stroke { width: radius * 1.6, line_cap: LineCap::Round, ..Default::default() };
    let mut paint = Paint::default();
    let color = |i: usize, alpha: u8| {
        let [_, r, g, b] = COLORS[i].to_be_bytes();
        Color::from_rgba8(r, g, b, alpha)
    };
    target.fill(Color::BLACK);
    let mut figures = figures.to_vec();
    figures.sort_by(|a, b| view.local(b[1])[2].total_cmp(&view.local(a[1])[2]));
    for marks in figures {
        let local = marks.map(|v| view.local(v));
        for (i, (from, to)) in LINKS.into_iter().enumerate() {
            let (mut a, mut b) = (local[from], local[to]);
            if a[2] <= NEAR && b[2] <= NEAR {
                continue;
            }
            if a[2] <= NEAR {
                a = clip(a, b)
            }
            if b[2] <= NEAR {
                b = clip(b, a)
            }
            let (x, y) = view.screen(a);
            let (u, v) = view.screen(b);
            let mut path = PathBuilder::new();
            path.move_to(x, y);
            path.line_to(u, v);
            if let Some(path) = path.finish() {
                paint.set_color(color(i, 153));
                target.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        for (i, p) in local.into_iter().enumerate() {
            if p[2] <= NEAR {
                continue;
            }
            let (x, y) = view.screen(p);
            if let Some(circle) = PathBuilder::from_circle(x, y, radius) {
                paint.set_color(color(i, 255));
                target.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }
}
