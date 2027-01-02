// SPDX-License-Identifier: AGPL-3.0-or-later

// 光影自左向右掠过，画面暗下再亮起

struct Params { amount: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let phase = clamp(p * 1.7 - (uv.x * 0.8 + uv.y * 0.2) * 0.7, 0.0, 1.0);
    let night = pow(sin(3.14159265 * phase), 1.6) * params.amount / 100.0;
    let c = mix(from_at(uv), to_at(uv), smoothstep(0.4, 0.6, phase));
    // 入夜偏暖，深夜偏蓝，天亮偏金
    let dusk = exp(-pow((phase - 0.2) * 9.0, 2.0)) + exp(-pow((phase - 0.8) * 9.0, 2.0));
    let moon = vec3<f32>(luma(c.rgb)) * vec3<f32>(0.10, 0.16, 0.34) + c.rgb * vec3<f32>(0.06, 0.09, 0.18);
    let sun = c.rgb * vec3<f32>(1.25, 0.92, 0.62);
    let live = smoothstep(0.0, 0.05, phase) * (1.0 - smoothstep(0.95, 1.0, phase));
    let warm = mix(c.rgb, sun, dusk * live * 0.7 * params.amount / 100.0);
    return vec4<f32>(mix(warm, moon, night), c.a);
}
