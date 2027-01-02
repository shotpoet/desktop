// SPDX-License-Identifier: AGPL-3.0-or-later

// 雪花噪点盖过画面，伴随横向撕裂

struct Params { noise: f32 }

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let cover = 1.0 - abs(p * 2.0 - 1.0);
    let tick = floor(p * 24.0);
    let band = floor(uv.y * 18.0 + 3.0 * hash(vec2<f32>(tick, 4.0), 1.0));
    let torn = step(1.0 - cover * 0.85, hash(vec2<f32>(band, tick), 5.0));
    let shift = (hash(vec2<f32>(band, tick), 9.0) - 0.5) * 0.35 * cover * torn;
    let x = fract(uv.x + shift + 1.0);
    let split = 0.014 * cover;
    let first = p < 0.5;
    let at = vec2<f32>(x, uv.y);
    let g = select(to_at(at), from_at(at), first);
    let left = clamp(at - vec2<f32>(split, 0.0), vec2<f32>(0.0), vec2<f32>(1.0));
    let right = clamp(at + vec2<f32>(split, 0.0), vec2<f32>(0.0), vec2<f32>(1.0));
    let r = select(to_at(left).r, from_at(left).r, first);
    let b = select(to_at(right).b, from_at(right).b, first);
    let grain = floor(uv * frame.size / max(frame.size.y / 360.0, 1.0));
    let snow = hash(grain, tick + 21.0);
    let heavy = params.noise / 100.0;
    let veil = smoothstep(0.25, 1.0, cover) * mix(0.35, 1.0, heavy);
    let fleck = step(1.0 - 0.5 * cover * heavy, hash(grain, tick + 57.0));
    let base = vec3<f32>(r, g.g, b);
    return vec4<f32>(mix(base, vec3<f32>(snow * snow * 0.7), max(veil * 0.92, fleck * 0.8 * cover)), g.a);
}
