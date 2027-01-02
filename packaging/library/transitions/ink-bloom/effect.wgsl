// SPDX-License-Identifier: AGPL-3.0-or-later

// 墨迹从四处晕开，边缘带深色水痕，下一个画面在墨里显出来

struct Params { strength: f32, softness: f32 }

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn value_noise(p: vec2<f32>, seed: f32) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(hash(i, seed), hash(i + vec2<f32>(1.0, 0.0), seed), u.x);
    let b = mix(hash(i + vec2<f32>(0.0, 1.0), seed), hash(i + vec2<f32>(1.0, 1.0), seed), u.x);
    return mix(a, b, u.y);
}

// 多层噪声，结果在 0 到 1 之间
fn fbm(p: vec2<f32>, seed: f32) -> f32 {
    var sum = 0.0;
    var gain = 0.5;
    var q = p;
    for (var k = 0; k < 5; k++) {
        sum += gain * value_noise(q, seed + f32(k));
        q = q * 2.03 + vec2<f32>(17.0, 9.0);
        gain *= 0.5;
    }
    return sum / 0.96875;
}

// 以画面高度为 1 的坐标
fn square(uv: vec2<f32>) -> vec2<f32> {
    return uv * vec2<f32>(frame.size.x / frame.size.y, 1.0);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let q = square(uv);
    let far = square(vec2<f32>(1.0));
    var near = 9.0;
    for (var k = 0; k < 4; k++) {
        let seed = vec2<f32>(f32(k), 3.0);
        let centre = vec2<f32>(0.15 + 0.7 * hash(seed, 5.0), 0.15 + 0.7 * hash(seed, 8.0)) * far;
        near = min(near, length(q - centre) + 0.12 * hash(seed, 2.0));
    }
    let edge = near + 0.42 * (fbm(q * 3.2, 1.0) - 0.5) + 0.05 * (fbm(q * 16.0, 4.0) - 0.5);
    let reach = mix(-0.2, max(far.x, far.y) * 0.6 + 0.35, mix(p, ease(p), 0.5));
    let soft = 0.004 + 0.06 * params.softness / 100.0;
    let past = reach - edge;
    let inside = smoothstep(-soft, soft, past);
    let rim = smoothstep(-0.05 - soft, -0.004, past) * smoothstep(0.2, 0.0, past) * (1.0 - smoothstep(0.85, 1.0, p));
    let c = mix(from_at(uv), to_at(uv), inside);
    return vec4<f32>(c.rgb * (1.0 - rim * params.strength / 100.0), c.a);
}
