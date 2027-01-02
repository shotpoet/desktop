// SPDX-License-Identifier: AGPL-3.0-or-later

// 漫画速度线冲向中心，闪白后向外散开

struct Params { colour: vec4<f32>, lines: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let q = (uv - vec2<f32>(0.5)) * vec2<f32>(frame.size.x / frame.size.y, 1.0);
    let r = length(q);
    let corner = 0.5 * length(vec2<f32>(frame.size.x / frame.size.y, 1.0));
    let a = atan2(q.y, q.x) / 6.2831853 + 0.5;
    let cover = 1.0 - abs(p * 2.0 - 1.0);
    let tick = floor(p * 14.0);
    let many = mix(0.5, 1.5, params.lines / 100.0);
    var ink = 0.0;
    for (var k = 0; k < 3; k++) {
        let count = round((46.0 + 38.0 * f32(k)) * many);
        let slot = floor(a * count);
        let f = abs(fract(a * count) - 0.5) * 2.0;
        let h = hash(vec2<f32>(slot, f32(k)), tick);
        let start = mix(corner * 1.12, -0.12, cover * cover * (3.0 - 2.0 * cover)) + 0.34 * h;
        let wide = clamp((r - start) * 2.6, 0.0, 1.0);
        ink = max(ink, smoothstep(wide + 0.04, wide - 0.04, f) * step(0.001, wide));
    }
    let at = vec2<f32>(0.5) + (uv - vec2<f32>(0.5)) * (1.0 - 0.16 * cover);
    let c = select(to_at(at), from_at(at), p < 0.5);
    let drawn = mix(c.rgb, params.colour.rgb, ink);
    return vec4<f32>(mix(drawn, vec3<f32>(1.0), smoothstep(0.82, 1.0, cover)), c.a);
}
