// SPDX-License-Identifier: AGPL-3.0-or-later

// 胶片被烧穿，焦黑的边缘带火光向外扩散

struct Params { glow: f32 }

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
    let far = length(square(vec2<f32>(0.56, 0.54)));
    let d = length(q - square(vec2<f32>(0.56, 0.46))) + 0.42 * (fbm(q * 4.0, 2.0) - 0.5) + 0.10 * (fbm(q * 19.0, 6.0) - 0.5);
    let past = mix(-0.2, far + 0.42, p * (0.4 + 0.6 * p)) - d;
    let hole = smoothstep(0.0, 0.012, past);
    let live = (1.0 - smoothstep(0.88, 1.0, p)) * smoothstep(0.0, 0.04, p);
    let black = smoothstep(-0.16, -0.01, past) * live;
    let fire = live * params.glow / 60.0;
    let spark = exp(-pow((past + 0.008) * 62.0, 2.0)) * fire;
    let warm = exp(-pow((past + 0.05) * 15.0, 2.0)) * fire * (0.5 + 0.8 * fbm(q * 34.0 + vec2<f32>(p * 9.0), 11.0));
    let sheet = from_at(uv);
    let burnt = sheet.rgb * (1.0 - 0.97 * black) + vec3<f32>(1.0, 0.22, 0.02) * warm * 0.55;
    let c = mix(vec4<f32>(burnt, sheet.a), to_at(uv), hole);
    return vec4<f32>(c.rgb + vec3<f32>(2.2, 0.95, 0.22) * spark, c.a);
}
