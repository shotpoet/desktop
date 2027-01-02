// SPDX-License-Identifier: AGPL-3.0-or-later

// 前一个画面虚化成光斑，下一个画面由虚变实

struct Params { size: f32 }

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// 超出画面的坐标按镜像折回
fn folded(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(1.0) - abs(vec2<f32>(1.0) - abs(uv));
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let out = ease(1.0 - abs(p * 2.0 - 1.0));
    let radius = 0.09 * params.size / 100.0 * out;
    let aspect = vec2<f32>(frame.size.y / frame.size.x, 1.0);
    let m = smoothstep(0.38, 0.62, p);
    let at0 = vec2<f32>(0.5) + (uv - vec2<f32>(0.5)) * (1.0 - 0.05 * out);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var k = 0; k < 64; k++) {
        let r = sqrt((f32(k) + 0.5) / 64.0);
        let a = f32(k) * 2.39996;
        let at = folded(at0 + vec2<f32>(cos(a), sin(a)) * r * radius * aspect);
        let c = mix(from_at(at).rgb, to_at(at).rgb, m);
        // 亮处占比更大，虚化后成为光斑
        let w = 1.0 + 7.0 * out * pow(clamp(luma(c), 0.0, 1.0), 3.0);
        sum += c * w;
        weight += w;
    }
    return vec4<f32>(sum / weight, mix(from_at(uv).a, to_at(uv).a, m));
}
