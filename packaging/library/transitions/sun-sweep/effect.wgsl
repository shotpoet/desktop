// SPDX-License-Identifier: AGPL-3.0-or-later

// 一束暖光斜着扫过画面，光过之处换成下一个画面

struct Params { direction: f32, warmth: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let x = select(uv.x, 1.0 - uv.x, params.direction > 0.5);
    let d = x * 0.86 + uv.y * 0.24 - mix(-0.3, 1.4, p);
    let live = smoothstep(0.0, 0.14, p) * (1.0 - smoothstep(0.86, 1.0, p));
    let c = mix(from_at(uv), to_at(uv), smoothstep(0.09, -0.09, d));
    let warm = params.warmth / 100.0;
    let wide = mix(vec3<f32>(1.0), vec3<f32>(1.0, 0.5, 0.14), warm) * exp(-pow(d / 0.27, 2.0)) * 0.42;
    let core = mix(vec3<f32>(1.0), vec3<f32>(1.0, 0.86, 0.6), warm) * exp(-pow(d / 0.07, 2.0)) * 0.6;
    let rays = 0.82 + 0.18 * sin((x * 0.24 - uv.y * 0.86) * 46.0) * sin((x * 0.24 - uv.y * 0.86) * 17.0);
    return vec4<f32>(c.rgb + (wide * rays + core) * live, c.a);
}
