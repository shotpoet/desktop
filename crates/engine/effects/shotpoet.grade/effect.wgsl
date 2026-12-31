struct Params { brightness: f32, contrast: f32, saturation: f32, temperature: f32, tint: f32, highlights: f32, shadows: f32, look: f32, strength: f32 }

fn away_from_grey(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    return mix(vec3<f32>(luma(rgb)), rgb, amount);
}

fn look_of(choice: i32, rgb: vec3<f32>) -> vec3<f32> {
    let l = luma(rgb);

    switch choice {
        case 1: { return clamp((away_from_grey(rgb, 1.35) - 0.5) * 1.12 + 0.5, vec3<f32>(0.0), vec3<f32>(1.0)); }
        case 2: { return vec3<f32>(rgb.r * 1.08 + 0.03, rgb.g + 0.01, rgb.b * 0.88); }
        case 3: { return vec3<f32>(rgb.r * 0.9, rgb.g + 0.01, rgb.b * 1.1 + 0.03); }
        case 4: { return vec3<f32>(l); }
        case 5: { return vec3<f32>(clamp((l - 0.5) * 1.45 + 0.5, 0.0, 1.0)); }
        case 6: {
            let sepia = vec3<f32>(
                dot(rgb, vec3<f32>(0.393, 0.769, 0.189)),
                dot(rgb, vec3<f32>(0.349, 0.686, 0.168)),
                dot(rgb, vec3<f32>(0.272, 0.534, 0.131)),
            );

            return sepia * 0.82 + 0.08;
        }
        case 7: {
            let warm = smoothstep(0.1, 0.9, l);

            return mix(rgb, vec3<f32>(warm, mix(0.42, 0.62, warm), mix(0.48, 0.32, warm)) * l * 1.8, 0.35);
        }
        default: { return away_from_grey(rgb, 0.7) * 0.86 + 0.12; }
    }
}

fn effect(uv: vec2<f32>) -> vec4<f32> {
    let source = sample(uv);
    var c = (source.rgb + params.brightness * 0.3 - 0.5) * (1.0 + params.contrast) + 0.5;

    c = away_from_grey(c, 1.0 + params.saturation);
    c += vec3<f32>(params.temperature * 0.08, params.tint * 0.06, -params.temperature * 0.08);

    let l = luma(c);

    c += params.highlights * 0.25 * smoothstep(0.5, 1.0, l) + params.shadows * 0.25 * (1.0 - smoothstep(0.0, 0.5, l));

    let choice = i32(round(params.look));

    if (choice > 0) {
        c = mix(c, look_of(choice, clamp(c, vec3<f32>(0.0), vec3<f32>(1.0))), params.strength);
    }

    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), source.a);
}
