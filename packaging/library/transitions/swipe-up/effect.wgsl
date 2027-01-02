// SPDX-License-Identifier: AGPL-3.0-or-later

// 像刷短视频一样上滑到下一个画面

struct Params { radius: f32 }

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
    let hold = ease(p / 0.22) * (1.0 - ease((p - 0.72) / 0.28));
    let scale = 1.0 - 0.07 * hold;
    let aspect = frame.size.x / frame.size.y;
    let q = (uv - vec2<f32>(0.5)) / scale;
    let pitch = 1.0 + 0.05 * hold;
    let t = clamp((p - 0.12) / 0.7, 0.0, 1.0);
    let y = q.y + pitch * (1.0 - pow(1.0 - t, 3.0)) * ease(t * 2.5);
    let second = y > pitch * 0.5;
    let local = vec2<f32>(q.x, select(y, y - pitch, second));
    let corner = 0.12 * params.radius / 100.0 * hold;
    let d = rounded(local * vec2<f32>(aspect, 1.0), vec2<f32>(aspect, 1.0) * 0.5, corner);
    let at = clamp(local + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let c = select(from_at(at), to_at(at), second);
    let inside = select(1.0, smoothstep(0.002, -0.002, d), hold > 0.001);
    return mix(vec4<f32>(vec3<f32>(0.004), 1.0), c, inside);
}
