// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面泛白并出现水波，过渡到往事

struct Params { amount: f32 }

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// 超出画面的坐标按镜像折回
fn folded(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(1.0) - abs(vec2<f32>(1.0) - abs(uv));
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let cover = ease(1.0 - abs(p * 2.0 - 1.0));
    let q = (uv - vec2<f32>(0.5)) * vec2<f32>(frame.size.x / frame.size.y, 1.0);
    let r = length(q);
    let wave = sin(r * 34.0 - p * 22.0) * 0.012 * cover;
    let push = q / max(r, 0.001) * wave * vec2<f32>(frame.size.y / frame.size.x, 1.0);
    let mixed = smoothstep(0.35, 0.65, p);
    var sum = vec3<f32>(0.0);
    var alpha = 0.0;
    for (var k = 0; k < 12; k++) {
        let a = f32(k) * 2.39996;
        let d = sqrt((f32(k) + 0.5) / 12.0) * 0.022 * cover;
        let at = folded(uv + push + vec2<f32>(cos(a) * frame.size.y / frame.size.x, sin(a)) * d);
        let c = mix(from_at(at), to_at(at), mixed);
        sum += c.rgb;
        alpha += c.a;
    }
    let c = sum / 12.0;
    let warm = mix(c, vec3<f32>(luma(c)) * vec3<f32>(1.12, 1.0, 0.84), 0.55 * cover);
    let white = cover * params.amount / 100.0 * (0.55 + 0.45 * smoothstep(0.1, 0.8, r));
    return vec4<f32>(mix(warm, vec3<f32>(1.0, 0.985, 0.95), white), alpha / 12.0);
}
