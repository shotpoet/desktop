// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面随两次心跳收缩，第二次跳动时切换

struct Params { strength: f32, vignette: f32 }

fn beat(p: f32, at: f32, width: f32) -> f32 {
    let d = (p - at) / select(width * 2.2, width, p < at);
    return exp(-d * d);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let live = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.9, 1.0, p));
    let pulse = (0.6 * beat(p, 0.2, 0.05) + beat(p, 0.5, 0.06)) * live;
    let zoom = 1.0 - 0.3 * params.strength / 100.0 * pulse;
    let d = uv - vec2<f32>(0.5);
    var sum = vec4<f32>(0.0);
    for (var k = 0; k < 10; k++) {
        let at = vec2<f32>(0.5) + d * (zoom - 0.06 * pulse * f32(k) / 9.0);
        sum += mix(from_at(at), to_at(at), smoothstep(0.47, 0.53, p));
    }
    let c = sum / 10.0;
    let dark = smoothstep(0.15, 0.75, length(d)) * pulse * params.vignette / 100.0;
    return vec4<f32>(mix(c.rgb, c.rgb * vec3<f32>(0.35, 0.02, 0.03), dark), c.a);
}
