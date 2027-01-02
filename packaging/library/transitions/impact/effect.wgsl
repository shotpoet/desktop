// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面猛地推近，撞击时错位抖动并切换

struct Params { strength: f32 }

// 超出画面的坐标按镜像折回
fn folded(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(1.0) - abs(vec2<f32>(1.0) - abs(uv));
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let force = params.strength / 100.0;
    let d = uv - vec2<f32>(0.5);
    if (p < 0.5) {
        let t = p * 2.0;
        let rush = t * t * t * t;
        var sum = vec4<f32>(0.0);
        for (var k = 0; k < 16; k++) {
            sum += from_at(vec2<f32>(0.5) + d * (1.0 - 0.5 * force * rush - 0.16 * force * rush * f32(k) / 15.0));
        }
        return sum / 16.0;
    }
    let t = (p - 0.5) * 2.0;
    let fade = (1.0 - t) * (1.0 - t) * (1.0 - t);
    let shake = vec2<f32>(sin(t * 46.0), cos(t * 39.0)) * 0.045 * force * fade;
    let zoom = 1.0 - 0.3 * force * fade;
    let split = 0.022 * force * fade;
    let r = to_at(folded(vec2<f32>(0.5) + d * (zoom - split) + shake));
    let g = to_at(folded(vec2<f32>(0.5) + d * zoom + shake));
    let b = to_at(folded(vec2<f32>(0.5) + d * (zoom + split) + shake));
    let flash = 0.7 * force * exp(-t * 16.0) * (1.0 - t);
    return vec4<f32>(mix(vec3<f32>(r.r, g.g, b.b), vec3<f32>(1.0), flash), g.a);
}
