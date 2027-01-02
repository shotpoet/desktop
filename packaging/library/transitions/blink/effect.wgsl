// SPDX-License-Identifier: AGPL-3.0-or-later

// 像眨眼一样合上再睁开，睁开时下一个画面由模糊变清晰

struct Params { blur: f32 }

fn soft(to: bool, uv: vec2<f32>, radius: f32) -> vec4<f32> {
    var sum = vec4<f32>(0.0);
    let aspect = vec2<f32>(frame.size.y / frame.size.x, 1.0);
    for (var k = 0; k < 24; k++) {
        let r = sqrt((f32(k) + 0.5) / 24.0) * radius;
        let a = f32(k) * 2.39996;
        let at = clamp(uv + vec2<f32>(cos(a), sin(a)) * r * aspect, vec2<f32>(0.0), vec2<f32>(1.0));
        if (to) {
            sum += to_at(at);
        } else {
            sum += from_at(at);
        }
    }
    return sum / 24.0;
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let open = select(smoothstep(0.45, 1.0, p), 1.0 - smoothstep(0.0, 0.42, p), p < 0.45);
    let x = (uv.x - 0.5) * 2.0;
    let gap = open * (1.18 - 0.42 * x * x) * 0.82 - abs(uv.y - 0.5);
    let light = smoothstep(-0.005, 0.07 + 0.05 * (1.0 - open), gap);
    let c = soft(p >= 0.45, uv, 0.05 * params.blur / 100.0 * (1.0 - open));
    return vec4<f32>(c.rgb * light, c.a);
}
