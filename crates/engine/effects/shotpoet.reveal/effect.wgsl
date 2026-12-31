struct Params { shape: f32, second: f32, progress: f32, x: f32, y: f32, w: f32, h: f32, angle: f32, ratio: f32 }

// The edge is placed on the frame, so the picture's own point is carried there first: lengths are in frame heights.
fn effect(uv: vec2<f32>) -> vec4<f32> {
    let source = sample(uv);
    let size = vec2<f32>(params.ratio, 1.0);
    let local = (uv - 0.5) * vec2<f32>(params.w, params.h) * size;
    let turn = radians(params.angle);
    let at = vec2<f32>(params.x, params.y) * size + vec2<f32>(local.x * cos(turn) - local.y * sin(turn), local.x * sin(turn) + local.y * cos(turn));
    let p = params.progress;
    let second = params.second > 0.5;
    var shown = 1.0;

    if (params.shape > 2.5) {
        let amount = select(1.0 - p, p, second);
        return vec4<f32>(mix(vec3<f32>(1.0), source.rgb, amount), source.a);
    }

    if (params.shape < 1.5) {
        let leftward = params.shape < 0.5;
        let line = select(p, 1.0 - p, leftward) * size.x;
        let beyond = smoothstep(line - 0.02 * size.x, line + 0.02 * size.x, at.x);

        shown = select(1.0 - beyond, beyond, second == leftward);
    } else {
        let radius = p * length(size) / 2.0;
        let beyond = smoothstep(radius - 0.02, radius + 0.02, distance(at, size / 2.0));

        shown = select(beyond, 1.0 - beyond, second);
    }

    return vec4<f32>(source.rgb, source.a * shown);
}
