// SPDX-License-Identifier: AGPL-3.0-or-later

// 下一个画面切成斜格，逐格从上下滑入

struct Params { count: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let count = max(round(params.count), 2.0);
    let lean = 0.16;
    let s = (uv.x + (uv.y - 0.5) * lean + lean * 0.5) / (1.0 + lean) * count;
    let index = clamp(floor(s), 0.0, count - 1.0);
    let start = index / count * 0.55;
    let t = clamp((p - start) / 0.4, 0.0, 1.0);
    let settle = 1.0 - pow(1.0 - t, 4.0);
    let side = select(-1.0, 1.0, fract(index * 0.5) > 0.25);
    let y = uv.y + side * (1.0 - settle) * 1.05;
    if (t <= 0.0 || y < 0.0 || y > 1.0) {
        return from_at(uv);
    }
    var c = to_at(vec2<f32>(uv.x, y));
    // 格线：白边夹黑线，最后收窄消失
    let wide = frame.size.x * (1.0 + lean) / count;
    let edge = min(s - index, index + 1.0 - s) * wide / frame.size.y;
    let border = min(edge, min(y, 1.0 - y) + 0.02);
    let soft = 1.0 / frame.size.y;
    let line = mix(0.014 * min(frame.size.x / frame.size.y, 1.0), -2.0 * soft, smoothstep(0.8, 0.97, p));
    c = mix(c, vec4<f32>(vec3<f32>(0.0), 1.0), smoothstep(line * 1.5 + soft, line * 1.5 - soft, border));
    return mix(c, vec4<f32>(1.0), smoothstep(line + soft, line - soft, border));
}
