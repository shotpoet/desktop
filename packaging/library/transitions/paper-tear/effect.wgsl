// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面像纸一样从中间撕开，露出白色毛边，两半分别移出

struct Params { direction: f32, thickness: f32 }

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

// 撕口的位置，`y` 沿撕口方向
fn tear(y: f32) -> f32 {
    return 0.5 + 0.16 * (fbm(vec2<f32>(y * 3.0, 2.0), 1.0) - 0.5) + 0.05 * (fbm(vec2<f32>(y * 16.0, 7.0), 3.0) - 0.5);
}

fn turned(at: vec2<f32>) -> vec2<f32> {
    return select(at, at.yx, params.direction > 0.5);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let w = turned(uv);
    let shift = 0.72 * ease(p);
    let lean = 0.10 * p * (w.y - 0.5);
    let edge = 0.3 + 1.4 * params.thickness / 100.0;
    let open = smoothstep(0.0, 0.06, p);
    var c = to_at(uv);
    var near = 1.0;
    for (var side = 0; side < 2; side++) {
        let s = select(-1.0, 1.0, side == 1);
        let at = vec2<f32>(w.x - s * (shift + lean), w.y);
        let past = (at.x - tear(at.y)) * s;
        let rag = (0.006 + 0.026 * fbm(vec2<f32>(at.y * 30.0, 4.0 + f32(side)), 6.0)) * edge;
        near = min(near, max(-past - rag, 0.0));
        if (past > 0.0) {
            if (all(at >= vec2<f32>(0.0)) && all(at <= vec2<f32>(1.0))) {
                c = from_at(turned(at));
                near = 1.0;
            }
        } else if (past > -rag * open) {
            c = vec4<f32>(vec3<f32>(0.78 + 0.2 * fbm(at * vec2<f32>(180.0, 120.0), 9.0)), 1.0);
            near = 1.0;
        }
    }
    let shade = 1.0 - 0.55 * open * (1.0 - smoothstep(0.9, 1.0, p)) * exp(-near * 26.0);
    return vec4<f32>(c.rgb * shade, c.a);
}
