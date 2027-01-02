// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面压成一条亮线再缩成一点，随后下一个画面亮起

struct Params { lines: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    if (p <= 0.0) {
        return from_at(uv);
    }
    if (p < 0.56) {
        let fall = smoothstep(0.0, 0.34, p);
        let pinch = smoothstep(0.32, 0.54, p);
        let tall = mix(1.0, 0.006, fall);
        let wide = mix(1.0, 0.004, pinch * pinch);
        let q = (uv - vec2<f32>(0.5)) / vec2<f32>(wide, tall);
        let inside = step(abs(q.x), 0.5) * step(abs(q.y), 0.5);
        let c = from_at(clamp(q + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0)));
        let hot = fall * fall;
        // 光晕按画面高度衰减，收成细线后才明显
        let off = max(abs(uv - vec2<f32>(0.5)) - vec2<f32>(wide, tall) * 0.5, vec2<f32>(0.0));
        let halo = exp(-off.y * 30.0) * exp(-off.x * frame.size.x / frame.size.y * 30.0) * hot * hot * 0.5 * (1.0 - inside);
        let lit = mix(c.rgb, vec3<f32>(1.0, 1.06, 1.15), hot * 0.92) * inside;
        let fade = 1.0 - smoothstep(0.5, 0.56, p);
        return vec4<f32>((lit + vec3<f32>(0.55, 0.75, 1.0) * halo) * fade, 1.0);
    }
    let on = smoothstep(0.6, 1.0, p);
    let c = to_at(uv);
    let row = step(0.5, fract(uv.y * 180.0));
    let scan = 1.0 - 0.7 * params.lines / 100.0 * (1.0 - on) * row;
    let roll = exp(-pow((uv.y - on * 1.3) * 7.0, 2.0)) * (1.0 - on) * smoothstep(0.56, 0.64, p);
    return vec4<f32>(c.rgb * on * scan + vec3<f32>(0.22) * roll, mix(1.0, c.a, on));
}
