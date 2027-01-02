// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面缩进带片孔的胶片，走过一格后放大

struct Params { direction: f32 }

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// 圆角矩形：`q` 以中心为原点、以画面高度为 1，内部为负
fn rounded(q: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let d = abs(q) - half_size + vec2<f32>(radius);
    return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - radius;
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let back = ease(p / 0.3) * (1.0 - ease((p - 0.7) / 0.3));
    let scale = 1.0 - 0.26 * back;
    let aspect = frame.size.x / frame.size.y;
    let way = select(1.0, -1.0, params.direction > 0.5);
    let q = (uv - vec2<f32>(0.5)) / scale;
    let pitch = 1.09;
    let y = q.y + way * pitch * ease((p - 0.2) / 0.6);
    let second = way * y > pitch * 0.5;
    let local = vec2<f32>(q.x, select(y, y - way * pitch, second));
    if (abs(local.x) <= 0.5 && abs(local.y) <= 0.5) {
        let at = local + vec2<f32>(0.5);
        return select(from_at(at), to_at(at), second);
    }
    // 片基与两侧片孔，长度以画面短边为 1
    let unit = min(aspect, 1.0);
    let out = (abs(q.x) - 0.5) * aspect / unit;
    let holes = round(7.0 / unit);
    let hole = vec2<f32>(out - 0.075, (fract(y / pitch * holes) - 0.5) * pitch / holes / unit);
    let inside = smoothstep(0.003, -0.003, rounded(hole, vec2<f32>(0.026, 0.036), 0.012));
    let base = vec3<f32>(0.012, 0.009, 0.007) + vec3<f32>(0.02, 0.012, 0.006) * smoothstep(0.14, 0.13, out);
    return vec4<f32>(mix(base, vec3<f32>(0.82, 0.78, 0.68), inside * step(0.0, out)), 1.0);
}
