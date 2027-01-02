// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面像录像带倒带一样快速上卷，带横向条纹

struct Params { speed: f32, noise: f32 }

fn ease(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// 画面排成一列，前半为前一个画面，后半为下一个画面
fn reel(x: f32, y: f32, turns: f32) -> vec4<f32> {
    let index = floor(y);
    let at = vec2<f32>(clamp(x, 0.0, 1.0), y - index);
    if (index < ceil(turns * 0.5)) {
        return from_at(at);
    }
    return to_at(at);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let turns = 2.0 + round(4.0 * params.speed / 100.0);
    let travel = turns * ease(p);
    let rate = 6.0 * p * (1.0 - p);
    let fast = clamp(rate / 1.5, 0.0, 1.0);
    let noisy = params.noise / 100.0 * fast;
    let tick = floor(p * 24.0);
    let row = floor(uv.y * 90.0);
    let tear = (hash(vec2<f32>(row, tick), 3.0) - 0.5) * step(0.82, hash(vec2<f32>(floor(uv.y * 14.0), tick), 7.0));
    let x = uv.x + 0.09 * noisy * tear + 0.006 * noisy * sin(uv.y * 40.0 + p * 60.0);
    var sum = vec4<f32>(0.0);
    for (var k = 0; k < 14; k++) {
        let off = (f32(k) / 13.0 - 0.5) * 0.14 * fast;
        let y = clamp(uv.y + travel + off, 0.0, turns + 0.99999);
        sum += vec4<f32>(reel(x + 0.004 * noisy, y, turns).r, reel(x, y, turns).g, reel(x - 0.004 * noisy, y, turns).b, 1.0);
    }
    let c = sum / 14.0;
    let band = smoothstep(0.93, 1.0, hash(vec2<f32>(floor(uv.y * 160.0), tick), 13.0)) * hash(vec2<f32>(floor(uv.x * 26.0), row + tick), 17.0);
    let grey = mix(c.rgb, vec3<f32>(luma(c.rgb)), 0.45 * noisy);
    return vec4<f32>(grey + vec3<f32>(0.75) * band * noisy, 1.0);
}
