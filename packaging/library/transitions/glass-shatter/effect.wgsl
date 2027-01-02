// SPDX-License-Identifier: AGPL-3.0-or-later

// 画面从一点裂开，碎片翻转缩小后落下

struct Params { size: f32 }

// 以画面高度为 1 的坐标
fn square(uv: vec2<f32>) -> vec2<f32> {
    return uv * vec2<f32>(frame.size.x / frame.size.y, 1.0);
}

fn site(cell: vec2<f32>) -> vec2<f32> {
    return cell + vec2<f32>(0.12) + 0.76 * vec2<f32>(hash(cell, 3.0), hash(cell, 11.0));
}

// 最近与次近的碎片中心距离，以及最近的格子
fn nearest(q: vec2<f32>) -> vec4<f32> {
    var first = 99.0;
    var second = 99.0;
    var found = vec2<f32>(0.0);
    let base = floor(q);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let cell = base + vec2<f32>(f32(x), f32(y));
            let d = length(q - site(cell));
            if (d < first) {
                second = first;
                first = d;
                found = cell;
            } else if (d < second) {
                second = d;
            }
        }
    }
    return vec4<f32>(first, second, found);
}

fn transition(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let p = clamp(progress, 0.0, 1.0);
    let grid = mix(11.0, 4.0, params.size / 100.0);
    let q = square(uv) * grid;
    let hit = square(vec2<f32>(0.46, 0.44)) * grid;
    let reach = length(square(vec2<f32>(1.0))) * grid;
    var c = to_at(uv);
    var shade = 1.0;
    let base = floor(q);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let cell = base + vec2<f32>(f32(x), f32(y));
            let centre = site(cell);
            let away = length(centre - hit) / reach;
            let t = clamp((p - 0.16 - away * 0.42 - 0.08 * hash(cell, 19.0)) / 0.36, 0.0, 1.0);
            let scale = 1.0 - t * t;
            if (scale < 0.02) {
                continue;
            }
            let turn = (hash(cell, 23.0) - 0.5) * 3.2 * t * t;
            let r = (q - centre - vec2<f32>(0.0, 0.55 * t * t)) / scale;
            let at = centre + vec2<f32>(r.x * cos(turn) + r.y * sin(turn), r.y * cos(turn) - r.x * sin(turn));
            let n = nearest(at);
            if (all(n.zw == cell)) {
                let crack_front = smoothstep(0.0, 0.05, p * 5.0 - length(at - hit) / reach * 2.2);
                let line = smoothstep(0.07, 0.01, n.y - n.x) * crack_front * smoothstep(0.0, 0.08, p);
                let source = at / grid / vec2<f32>(frame.size.x / frame.size.y, 1.0);
                let glint = 1.0 + 0.9 * t * (hash(cell, 31.0) - 0.35);
                let shard = from_at(clamp(source, vec2<f32>(0.0), vec2<f32>(1.0)));
                c = vec4<f32>(shard.rgb * glint + vec3<f32>(0.75, 0.85, 0.95) * line * 0.8, shard.a);
            }
        }
    }
    return c;
}
