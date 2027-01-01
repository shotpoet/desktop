//! 动效：缓动曲线与按目标值过渡的数值；曲线与时长同旧客户端的 CSS（`--ease-spring`、`ease-out`、`useTween`）

use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui_kit::*;

/// `--ease-spring` 的采样点：带轻微回弹
const SPRING: [f32; 33] = [
    0., 0.0275, 0.0969, 0.1913, 0.2981, 0.4079, 0.5141, 0.6123, 0.6998, 0.7756, 0.8392, 0.8914, 0.9328, 0.9648, 0.9886, 1.0055, 1.0169,
    1.0238, 1.0274, 1.0284, 1.0276, 1.0256, 1.023, 1.0199, 1.0168, 1.0138, 1.011, 1.0085, 1.0064, 1.0046, 1.0031, 1.0019, 1.,
];

/// 弹簧缓动，`t` 为 0 到 1 的进度
pub fn spring(t: f32) -> f32 {
    let t = t.clamp(0., 1.) * (SPRING.len() - 1) as f32;
    let index = (t as usize).min(SPRING.len() - 2);
    let fraction = t - index as f32;

    SPRING[index] + (SPRING[index + 1] - SPRING[index]) * fraction
}

/// CSS `ease-out`（`cubic-bezier(0, 0, 0.58, 1)`）
pub fn ease_out(t: f32) -> f32 {
    bezier(t, 0., 0., 0.58, 1.)
}

/// 三次缓出，同 `useTween`
pub fn cubic_out(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

fn bezier(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let x = x.clamp(0., 1.);
    let curve = |a: f32, b: f32, t: f32| 3. * a * (1. - t) * (1. - t) * t + 3. * b * (1. - t) * t * t + t * t * t;
    let (mut low, mut high) = (0f32, 1f32);

    for _ in 0..24 {
        let mid = (low + high) / 2.;
        if curve(x1, x2, mid) < x { low = mid } else { high = mid }
    }

    curve(y1, y2, (low + high) / 2.)
}

struct Track {
    from: f32,
    to: f32,
    start: Instant,
}

impl Track {
    /// 已停在 `value` 的过渡
    fn settled(value: f32) -> Self {
        let now = Instant::now();

        Self { from: value, to: value, start: now.checked_sub(Duration::from_secs(60)).unwrap_or(now) }
    }

    /// 目标变化时从当前值重新开始，返回当前值与是否仍在过渡
    fn step(&mut self, target: f32, milliseconds: u64, ease: fn(f32) -> f32) -> (f32, bool) {
        let now = Instant::now();
        let progress = |track: &Self| (now.duration_since(track.start).as_secs_f32() * 1000. / milliseconds as f32).min(1.);
        let value = |track: &Self| track.from + (track.to - track.from) * ease(progress(track));

        if (self.to - target).abs() > f32::EPSILON {
            self.from = value(self);
            self.to = target;
            self.start = now;
        }

        (value(self), progress(self) < 1.)
    }
}

thread_local! {
    static TRACKS: RefCell<HashMap<String, Track>> = RefCell::new(HashMap::new());
}

/// 当前过渡到 `target` 的数值：第一次见到某个 `key` 时直接取目标值；目标变化时从当前值起在 `milliseconds` 内按 `ease` 过渡，期间持续请求重绘
pub fn tween(window: &mut Window, key: &str, target: f32, milliseconds: u64, ease: fn(f32) -> f32) -> f32 {
    let (value, running) = TRACKS.with(|tracks| {
        tracks.borrow_mut().entry(key.to_owned()).or_insert_with(|| Track::settled(target)).step(target, milliseconds, ease)
    });

    if running {
        window.request_animation_frame();
    }

    value
}

/// 同 `tween`，进度随元素保存：元素移除后清空，再次显示时直接取目标值
pub fn element_tween(
    window: &mut Window,
    cx: &mut App,
    key: impl Into<ElementId>,
    target: f32,
    milliseconds: u64,
    ease: fn(f32) -> f32,
) -> f32 {
    let track = window.use_keyed_state(key, cx, |_, _| Track::settled(target));
    let (value, running) = track.update(cx, |track, _| track.step(target, milliseconds, ease));

    if running {
        window.request_animation_frame();
    }

    value
}

/// 整数的过渡（积分余额）：500ms 三次缓出，四舍五入
pub fn tween_int(window: &mut Window, key: &str, target: i64) -> i64 {
    tween(window, key, target as f32, 500, cubic_out).round() as i64
}

/// 入场的时长、上移距离与相邻两项错开的时间
const ENTER_MS: u64 = 420;
const ENTER_RISE: f32 = 12.;
const ENTER_STEP: u64 = 40;
const ENTER_MAX: usize = 8;

/// 第 `index` 个卡片的入场：淡入并上移，依次错开，第 8 个之后同时出现
pub fn enter(id: impl Into<ElementId>, index: usize, child: impl IntoElement) -> AnyElement {
    let delay = (index.min(ENTER_MAX) as u64 * ENTER_STEP) as f32;
    let total = ENTER_MS as f32 + delay;

    div()
        .relative()
        .child(child)
        .with_animation(id, Animation::new(Duration::from_millis(total as u64)), move |element, t| {
            let t = cubic_out(((t * total - delay) / ENTER_MS as f32).clamp(0., 1.));

            if t >= 1. { element } else { element.opacity(t).top(px(ENTER_RISE * (1. - t))) }
        })
        .into_any_element()
}

/// 页面切换：淡入并上移 8
pub fn page(id: impl Into<ElementId>, child: impl IntoElement) -> AnyElement {
    div()
        .relative()
        .size_full()
        .child(child)
        .with_animation(id, Animation::new(Duration::from_millis(360)), |element, t| {
            let t = cubic_out(t);

            if t >= 1. { element } else { element.opacity(t).top(px(8. * (1. - t))) }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn curves_start_at_zero_and_end_at_one() {
        for ease in [spring, ease_out, cubic_out] {
            assert!(ease(0.).abs() < 1e-3);
            assert!((ease(1.) - 1.).abs() < 1e-3);
        }
        assert!(spring(0.5) > 0.9);
        assert!(ease_out(0.5) > 0.5);
    }
}
