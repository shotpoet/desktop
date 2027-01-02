// SPDX-License-Identifier: AGPL-3.0-or-later

// 漫画网点由小变大，铺满后换成下一个画面

struct Params { dots: f32, direction: f32 }

// 以画面高度为 1 的坐标
fn square(uv: vec2<f32>) -> vec2<f32> {
    return uv * vec2<f32>(frame.size.x / frame.size.y, 1.0);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let way = i32(round(params.direction));
    var s = uv.x;
    if (way == 1) {
        s = 1.0 - uv.x;
    } else if (way == 2) {
        s = uv.y;
    } else if (way == 3) {
        s = 1.0 - uv.y;
    }
    let grid = mix(60.0, 14.0, params.dots / 100.0);
    let q = square(uv) * grid;
    // 斜放的网格，相邻行错开
    let turned = vec2<f32>(q.x + q.y, q.y - q.x) * 0.70710678;
    let d = length(fract(turned) - vec2<f32>(0.5));
    let soft = 1.5 * grid / frame.size.y;
    let size = mix(-0.05 - soft, 0.76 + soft, clamp(p * 1.9 - s * 0.9, 0.0, 1.0));
    return mix(from_at(uv), to_at(uv), smoothstep(size + soft, size - soft, d));
}
