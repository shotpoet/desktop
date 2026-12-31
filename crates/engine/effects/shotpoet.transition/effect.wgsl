struct Params { shape: f32, from_blank: f32, to_blank: f32, reversed: f32 }

fn first_at(uv: vec2<f32>) -> vec3<f32> {
    if (params.from_blank > -0.5) { return vec3<f32>(params.from_blank); }

    return to_display(max(from_at(uv).rgb, vec3<f32>(0.0)));
}

fn second_at(uv: vec2<f32>) -> vec3<f32> {
    if (params.to_blank > -0.5) { return vec3<f32>(params.to_blank); }

    return to_display(max(to_at(uv).rgb, vec3<f32>(0.0)));
}

// Whole pixels, so that a sliding picture stays sharp.
fn slid(uv: vec2<f32>, p: f32, along: vec2<f32>) -> vec3<f32> {
    let shift = round(p * dot(frame.size, abs(along))) / dot(frame.size, abs(along));
    let at = uv + along * shift;

    if (at.x < 0.0 || at.x >= 1.0 || at.y < 0.0 || at.y >= 1.0) { return second_at(at - along); }

    return first_at(at);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = select(clamp(progress, 0.0, 1.0), 1.0 - clamp(progress, 0.0, 1.0), params.reversed > 0.5);
    var c = vec3<f32>(0.0);

    switch i32(round(params.shape)) {
        case 1, 2: {
            let level = vec3<f32>(params.shape - 1.0);

            if (p < 0.5) { c = mix(first_at(uv), level, p * 2.0); } else { c = mix(level, second_at(uv), p * 2.0 - 1.0); }
        }
        case 3: { c = slid(uv, p, vec2<f32>(1.0, 0.0)); }
        case 4: { c = slid(uv, p, vec2<f32>(-1.0, 0.0)); }
        case 5: { c = slid(uv, p, vec2<f32>(0.0, 1.0)); }
        case 6: { c = slid(uv, p, vec2<f32>(0.0, -1.0)); }
        case 7: { c = mix(first_at(uv), second_at(uv), smoothstep(-0.02, 0.02, uv.x - (1.0 - p))); }
        case 8: { c = mix(second_at(uv), first_at(uv), smoothstep(-0.02, 0.02, uv.x - p)); }
        case 9: {
            let radius = p * length(frame.size) / 2.0;
            let soft = 0.02 * frame.size.y;

            c = mix(second_at(uv), first_at(uv), smoothstep(radius - soft, radius + soft, distance(uv * frame.size, frame.size / 2.0)));
        }
        case 10: { c = mix(first_at((uv - 0.5) / (1.0 + 0.6 * p) + 0.5), second_at(uv), smoothstep(0.0, 1.0, p)); }
        default: { c = mix(first_at(uv), second_at(uv), p); }
    }

    return vec4<f32>(from_display(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
