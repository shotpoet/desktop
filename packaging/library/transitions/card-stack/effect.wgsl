// SPDX-License-Identifier: AGPL-3.0-or-later

// 前一个画面缩小后退，下一个画面像卡片一样盖上来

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
    let aspect = frame.size.x / frame.size.y;
    let wide = vec2<f32>(aspect, 1.0);
    let t = 1.0 - pow(1.0 - p, 3.0) * (1.0 - ease(p) * 0.35);
    let slide = ease(p) * 0.5 + t * 0.5;
    var way = vec2<f32>(0.0, 1.0);
    let pickd = i32(round(params.direction));
    if (pickd == 1) {
        way = vec2<f32>(0.0, -1.0);
    } else if (pickd == 2) {
        way = vec2<f32>(1.0, 0.0);
    } else if (pickd == 3) {
        way = vec2<f32>(-1.0, 0.0);
    }
    let centred = uv - vec2<f32>(0.5);
    let live = smoothstep(0.0, 0.12, p) * (1.0 - smoothstep(0.88, 1.0, p));
    // 后退的卡片
    let back = centred / (1.0 - 0.14 * ease(p));
    let seen = select(1.0, smoothstep(0.002, -0.002, rounded(back * wide, wide * 0.5, 0.05 * ease(p))), p > 0.0);
    let old = from_at(clamp(back + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0)));
    var rgb = mix(from_at(uv).rgb * 0.06, old.rgb * (1.0 - 0.55 * ease(p)), seen);
    // 盖上来的卡片与它的投影
    let front = centred - way * (1.0 - slide) * 1.02;
    let d = rounded(front * wide, wide * 0.5, 0.05 * live);
    rgb *= 1.0 - 0.6 * live * exp(-max(d, 0.0) * 14.0);
    let on = select(smoothstep(0.002, -0.002, d), 1.0, p >= 1.0);
    let c = to_at(clamp(front + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0)));
    return vec4<f32>(mix(rgb, c.rgb, on), 1.0);
}
