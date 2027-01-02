// SPDX-License-Identifier: AGPL-3.0-or-later

// 烟雾漫过画面后散开，露出下一个画面

struct Params { colour: vec4<f32>, softness: f32 }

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

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let q = square(uv);
    let drift = vec2<f32>(p * 0.9, -p * 0.5);
    let bend = vec2<f32>(fbm(q * 2.2 + drift, 1.0), fbm(q * 2.2 - drift, 7.0)) - 0.5;
    let body = fbm(q * 2.6 + bend * 1.5 + drift, 3.0);
    let fine = fbm(q * 7.0 + bend * 3.0 + drift * 2.0, 9.0);
    let dense = clamp((body * 0.75 + fine * 0.25 - 0.28) / 0.44, 0.0, 1.0);
    let cover = 1.0 - abs(p * 2.0 - 1.0);
    let soft = 0.35 + 0.9 * params.softness / 100.0;
    let veil = ease((cover * (1.25 + soft) - (1.0 - dense) * 1.2) / soft);
    let c = mix(from_at(uv), to_at(uv), smoothstep(0.42, 0.58, p));
    let lit = params.colour.rgb * (0.45 + 0.65 * dense) * (0.8 + 0.4 * fine);
    return vec4<f32>(mix(c.rgb, lit, veil), mix(c.a, 1.0, veil));
}
