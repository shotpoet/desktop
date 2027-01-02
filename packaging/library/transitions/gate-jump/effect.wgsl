// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面上下错位跳动，带竖向划痕与漏光

struct Params { strength: f32, leak: f32 }

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let cover = ease(1.0 - abs(p * 2.0 - 1.0));
    let tick = floor(p * 12.0);
    let jump = (hash(vec2<f32>(tick, 1.0), 3.0) - 0.5) * 1.1 * params.strength / 100.0 * cover;
    let weave = (hash(vec2<f32>(tick, 2.0), 5.0) - 0.5) * 0.02 * cover;
    let y = fract(uv.y + jump);
    let at = vec2<f32>(clamp(uv.x + weave, 0.0, 1.0), y);
    let c = select(to_at(at), from_at(at), p < 0.5);
    // 两格之间的黑边
    let gap = smoothstep(0.03, 0.022, min(y, 1.0 - y)) * smoothstep(0.02, 0.06, abs(jump));
    var rgb = c.rgb * (1.0 - gap);
    for (var k = 0; k < 3; k++) {
        let x = hash(vec2<f32>(tick, f32(k)), 11.0);
        let line = smoothstep(1.6, 0.4, abs(uv.x - x) * frame.size.x / max(frame.size.y / 720.0, 1.0));
        rgb += vec3<f32>(0.5, 0.46, 0.36) * line * cover * step(0.35, hash(vec2<f32>(f32(k), tick), 13.0));
    }
    let side = exp(-uv.x * 3.4) + 0.7 * exp(-(1.0 - uv.x) * 5.0);
    let glow = vec3<f32>(1.0, 0.34, 0.06) * side * cover * params.leak / 60.0;
    return vec4<f32>(rgb + glow, c.a);
}
