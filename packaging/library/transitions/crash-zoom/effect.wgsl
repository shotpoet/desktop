// SPDX-License-Identifier: AGPL-3.0-or-later

// 镜头急速推近并带径向模糊，在最近处切换

struct Params { strength: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let force = params.strength / 100.0;
    let first = p < 0.5;
    let t = select((1.0 - p) * 2.0, p * 2.0, first);
    let rush = t * t * t;
    let close = select(0.55, 0.78, first) * force * rush;
    let smear = 0.34 * force * rush;
    let d = uv - vec2<f32>(0.5);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    let jitter = hash(floor(uv * frame.size), 3.0);
    for (var k = 0; k < 24; k++) {
        let f = (f32(k) + jitter) / 24.0;
        let at = vec2<f32>(0.5) + d * (1.0 - close) * (1.0 - smear * f);
        let w = 1.0 - 0.6 * f;
        if (first) {
            sum += from_at(at) * w;
        } else {
            sum += to_at(at) * w;
        }
        weight += w;
    }
    return sum / weight;
}
