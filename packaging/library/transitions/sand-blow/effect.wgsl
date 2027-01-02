// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面化成细沙，随风吹散

struct Params { direction: f32 }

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
    let left = params.direction > 0.5;
    let s = select(uv.x, 1.0 - uv.x, left);
    let wind = select(1.0, -1.0, left);
    let q = square(uv);
    let front = mix(-0.14, 1.6, p);
    let wave = 0.5 * (fbm(vec2<f32>(q.x * 2.0, q.y * 4.0), 2.0) - 0.5);
    let grain = floor(uv * frame.size / max(frame.size.y / 480.0, 1.0));
    let h = hash(grain, 5.0);
    let past = (front - s - wave) / 0.4;
    // 沙粒从上风处吹来，离得越远越稀
    let blown = clamp(past, 0.0, 1.0);
    let travel = blown * (0.08 + 0.3 * h);
    let source = vec2<f32>(uv.x - wind * travel, uv.y + 0.07 * blown * (fbm(q * 5.0 + vec2<f32>(p * 3.0, 0.0), 8.0) - 0.5));
    let keep = step(blown * blown * 1.02, hash(grain, 9.0)) * step(past, 1.0);
    let sand = from_at(clamp(source, vec2<f32>(0.0), vec2<f32>(1.0)));
    let dusty = mix(sand.rgb, sand.rgb * vec3<f32>(1.06, 0.95, 0.78), blown);
    let c = mix(to_at(uv), vec4<f32>(dusty, sand.a), keep);
    return select(c, from_at(uv), past <= 0.0);
}
