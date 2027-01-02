//! 动效：缓动曲线与按目标值过渡的数值；曲线与时长同旧客户端的 CSS（`--ease-spring`、`ease-out`、`useTween`）

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui_kit::*;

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

thread_local! {
    static STILL: Cell<bool> = const { Cell::new(false) };
}

/// 开关减弱动态效果：开启后过渡直接到达终点，循环动画停在首帧
pub fn set_still(still: bool, cx: &mut App) {
    STILL.set(still);
    cx.set_reduce_motion(still);
}

pub(super) struct Track {
    from: f32,
    to: f32,
    start: Instant,
}

impl Track {
    /// 已停在 `value` 的过渡
    pub(super) fn settled(value: f32) -> Self {
        let now = Instant::now();

        Self { from: value, to: value, start: now.checked_sub(Duration::from_secs(60)).unwrap_or(now) }
    }

    /// 目标变化时从当前值重新开始，返回当前值与是否仍在过渡
    pub(super) fn step(&mut self, target: f32, milliseconds: u64, ease: fn(f32) -> f32) -> (f32, bool) {
        if STILL.get() {
            *self = Self::settled(target);
            return (target, false);
        }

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

/// 循环播放的明暗、漂移与扫光，每秒 30 帧；`milliseconds` 取 100 的倍数，同时播放的循环动画在同一时刻重画
pub fn cycle(milliseconds: u64) -> Animation {
    Animation::new(Duration::from_millis(milliseconds)).repeat_synced().with_steps((milliseconds * 30 / 1000) as usize)
}

/// 放进自行计时的循环动画里，让界面每秒重画 30 帧
pub fn tick(id: impl Into<ElementId>) -> impl IntoElement {
    div().absolute().with_animation(id, cycle(1000), |tick, _| tick)
}

/// 图标持续旋转，`milliseconds` 一圈；旋转期间不重建界面
pub fn spin(icon: Svg, milliseconds: u64) -> Svg {
    icon.with_timed_transformation(
        TimedTransformation::rotation(Duration::from_millis(milliseconds), Transformation::default()).with_max_fps(60.),
    )
}

/// 登记正在显示的弹层或弹窗，同时清掉已关闭的
pub(super) fn enlist(open: &mut Vec<WeakEntity<bool>>, leaving: &Entity<bool>) {
    let id = leaving.entity_id();

    open.retain(|shown| shown.upgrade().is_some());

    if !open.iter().any(|shown| shown.entity_id() == id) {
        open.push(leaving.downgrade());
    }
}

/// 先播放消失动画再关闭：把 `leaving` 置为真，`milliseconds` 后执行 `then`，仍在显示时恢复原样
pub fn leave(
    leaving: &Entity<bool>,
    milliseconds: u64,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    if *leaving.read(cx) {
        return;
    }

    if cx.reduce_motion() {
        window.defer(cx, then);
        return;
    }

    leaving.update(cx, |leaving, cx| {
        *leaving = true;
        cx.notify();
    });

    let leaving = leaving.downgrade();

    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(Duration::from_millis(milliseconds)).await;

            let _ = cx.update(|window, cx| {
                then(window, cx);
                let _ = leaving.update(cx, |leaving, cx| {
                    *leaving = false;
                    cx.notify();
                });
            });
        })
        .detach();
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
        for ease in [ease_out, cubic_out] {
            assert!(ease(0.).abs() < 1e-3);
            assert!((ease(1.) - 1.).abs() < 1e-3);
        }
        assert!(ease_out(0.5) > 0.5);
    }
}
