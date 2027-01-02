// SPDX-License-Identifier: AGPL-3.0-or-later

// 几道笔触来回刷过，依次刷出下一个画面

struct Params { direction: f32, strips: f32 }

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

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let down = params.direction > 0.5;
    let w = select(uv, uv.yx, down);
    let long = select(frame.size.x / frame.size.y, frame.size.y / frame.size.x, down);
    let count = max(round(params.strips), 2.0);
    // 笔触略微倾斜，边界带起伏
    let t = w.y + (w.x - 0.5) * 0.10 + 0.05 / count * (fbm(vec2<f32>(w.x * long * 6.0, 3.0), 2.0) - 0.5) * 4.0;
    let row = clamp(floor(t * count), 0.0, count - 1.0);
    let back = fract(row * 0.5) > 0.25;
    let s = select(w.x, 1.0 - w.x, back);
    let each = 1.0 / (1.0 + (count - 1.0) * 0.55);
    let local = (p - row * 0.55 * each) / each;
    let bristle = fbm(vec2<f32>(s * long * 2.5 + row * 7.0, t * count * 22.0), 5.0 + row);
    let reach = mix(-0.35, 1.4, ease(local));
    let past = reach - s - 0.55 * (bristle - 0.5);
    let inside = smoothstep(0.0, 0.03, past);
    let wet = smoothstep(0.0, 0.02, past) * smoothstep(0.16, 0.02, past) * (1.0 - smoothstep(0.9, 1.0, p));
    let c = mix(from_at(uv), to_at(uv), inside);
    return vec4<f32>(c.rgb * (1.0 - 0.45 * wet * bristle), c.a);
}
