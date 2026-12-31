struct Params { opacity: f32 }

// Layers are mixed in linear light. The alpha is the one that gives there what mixing as displayed gives over a middle grey.
fn effect(uv: vec2<f32>) -> vec4<f32> {
    let source = sample(uv);
    let alpha = clamp(source.a * params.opacity, 0.0, 1.0);
    let level = clamp(luma(source.rgb), 0.0, 1.0);

    if (alpha <= 0.0 || alpha >= 1.0 || abs(level - 0.5) < 0.02) {
        return vec4<f32>(source.rgb, alpha);
    }

    let under = pow(0.5, 2.4);
    let mixed = pow(0.5 + (level - 0.5) * alpha, 2.4);

    return vec4<f32>(source.rgb, clamp((mixed - under) / (pow(level, 2.4) - under), 0.0, 1.0));
}
