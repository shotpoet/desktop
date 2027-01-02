// SPDX-License-Identifier: AGPL-3.0-or-later

// 双色光线扫过，画面里的轮廓随之发亮

struct Params { colour: vec4<f32>, tint: vec4<f32> }

fn shot(to: bool, uv: vec2<f32>) -> vec3<f32> {
    if (to) {
        return to_at(uv).rgb;
    }
    return from_at(uv).rgb;
}

// 轮廓的强弱，按显示亮度计算
fn outline(to: bool, uv: vec2<f32>) -> f32 {
    let e = vec2<f32>(1.0, 1.0) * max(frame.size.y / 540.0, 1.0) / frame.size;
    let x = luma(to_display(shot(to, uv + vec2<f32>(e.x, 0.0)))) - luma(to_display(shot(to, uv - vec2<f32>(e.x, 0.0))));
    let y = luma(to_display(shot(to, uv + vec2<f32>(0.0, e.y)))) - luma(to_display(shot(to, uv - vec2<f32>(0.0, e.y))));
    return smoothstep(0.06, 0.4, length(vec2<f32>(x, y)));
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let d = uv.x - mix(-0.35, 1.35, p);
    let passed = d < 0.0;
    let live = smoothstep(0.0, 0.1, p) * (1.0 - smoothstep(0.9, 1.0, p));
    let near = exp(-pow(d / 0.2, 2.0)) * live;
    let hue = mix(params.colour.rgb, params.tint.rgb, smoothstep(-0.16, 0.16, d));
    let base = shot(passed, uv);
    let drawn = mix(base, base * 0.12, near) + hue * outline(passed, uv) * near * 2.6;
    let line = exp(-pow(d / 0.004, 2.0)) * 2.4 + exp(-pow(d / 0.03, 2.0)) * 0.55;
    return vec4<f32>(drawn + mix(hue, vec3<f32>(1.0), exp(-pow(d / 0.004, 2.0)) * 0.7) * line * live, 1.0);
}
