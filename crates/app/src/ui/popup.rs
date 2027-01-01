//! 弹层定位：弹出菜单、浮层与子菜单共用；弹层画在最上层，窗口大小的透明遮罩接收窗口内的按下并关闭弹层

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gpui_kit::*;

use crate::ui::motion::{self, cubic_out, ease_out, element_tween};

/// 弹层消失的时长
const LEAVE_MS: u64 = 140;

thread_local! {
    /// 正在显示的弹层，按打开的先后排列，值为真时正在消失
    static OPEN: RefCell<Vec<WeakEntity<bool>>> = const { RefCell::new(Vec::new()) };
}

/// 最上面的弹层淡出后执行 `then`，没有弹层时直接执行；用于一定会关闭弹层的操作
pub fn leave(window: &mut Window, cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    match OPEN.with_borrow(|open| open.iter().rev().find_map(WeakEntity::upgrade)) {
        Some(leaving) => motion::leave(&leaving, LEAVE_MS, window, cx, then),
        None => window.defer(cx, then),
    }
}

/// 触发元素的位置：绘制时记录，弹层据此定位；触发元素须是 `relative` 的并包含 `track()`
#[derive(Clone, Default)]
pub struct BoundsCell(Rc<Cell<Bounds<Pixels>>>);

impl BoundsCell {
    pub fn get(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    /// 铺满触发元素、只记录位置的不可见元素
    pub fn track(&self) -> impl IntoElement {
        let cell = self.0.clone();

        canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Below,
    Above,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
}

/// 弹层相对触发元素的位置：`gap` 为与触发元素的距离
#[derive(Clone, Copy)]
pub struct Place {
    pub side: Side,
    pub align: Align,
    pub gap: f32,
    /// 上下都放不下时改试右侧与左侧：浮层表单如此，菜单不换轴
    pub cross_axis: bool,
    /// 沿对齐方向的偏移：子菜单的首项与触发项对齐，上移 8
    pub align_offset: f32,
    /// 沿对齐方向放不下时改为另一端对齐（子菜单）
    pub flip_align: bool,
}

impl Place {
    pub const fn new(side: Side, align: Align, gap: f32) -> Self {
        Self { side, align, gap, cross_axis: true, align_offset: 0., flip_align: false }
    }

    /// 子菜单：触发项右侧 4（与父菜单的外缘重叠 4），首项与触发项对齐（上移 8），放不下时改为末项对齐
    pub const fn submenu() -> Self {
        Self { side: Side::Right, align: Align::Start, gap: 4., cross_axis: false, align_offset: -8., flip_align: true }
    }

    /// 沿对齐方向移动 `offset`
    pub const fn shifted(mut self, offset: f32) -> Self {
        self.align_offset = offset;
        self
    }

    /// 菜单：只在指定的一侧与对侧之间选
    pub const fn menu(mut self) -> Self {
        self.cross_axis = false;
        self
    }
}

/// 在触发元素的 `target` 旁显示 `child`，位置规则同 Base UI 的弹层：优先放在 `place.side`，放不下时换到对侧，
/// 再放不下依次试右侧与左侧，都放不下取溢出最少的一侧；沿对齐方向的位置内缩到窗口边缘 8 以内。
/// 窗口内其他位置按下或按 Esc 时淡出，随后调用 `on_dismiss`
pub fn popup(
    window: &mut Window,
    cx: &mut App,
    target: Bounds<Pixels>,
    place: Place,
    child: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let size = window.viewport_size();
    // 弹层持有焦点：Esc 与键盘操作落在弹层上，不会传到下面的对话框
    let focus = window.use_keyed_state("popup-focus", cx, |window, cx| {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        handle
    });
    let handle = focus.read(cx).clone();
    // 同一视图里可以叠放几个弹层，按触发元素的位置区分
    let spot = (f32::from(target.origin.x) as i32, f32::from(target.origin.y) as i32);
    let key = |name: &str| SharedString::from(format!("popup-{name}-{}-{}", spot.0, spot.1));
    let leaving = window.use_keyed_state(key("leaving"), cx, |_, _| false);
    let gone = *leaving.read(cx);
    let shown = element_tween(window, cx, key("shown"), if gone { 0. } else { 1. }, LEAVE_MS, ease_out);
    OPEN.with_borrow_mut(|open| motion::enlist(open, &leaving));
    let on_dismiss = Rc::new(on_dismiss);
    let dismiss = Rc::new(move |window: &mut Window, cx: &mut App| {
        let on_dismiss = on_dismiss.clone();
        motion::leave(&leaving, LEAVE_MS, window, cx, move |window, cx| on_dismiss(window, cx));
    });
    let esc = dismiss.clone();

    deferred(
        anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(
            div()
                .id("popup-backdrop")
                .track_focus(&handle)
                .w(size.width)
                .h(size.height)
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| dismiss(window, cx))
                .on_key_down(move |event, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        esc(window, cx);
                    }
                })
                .child(Placed {
                    child: Some(
                        div()
                            .occlude()
                            .child(child)
                            .relative()
                            // 从触发元素一侧移入
                            .with_animation(
                                "popup-fade",
                                Animation::new(Duration::from_millis(220)).with_easing(cubic_out),
                                move |element, t| {
                                    let shift = px(6. * (1. - t));
                                    let element = element.opacity(t * shown);

                                    match place.side {
                                        Side::Below => element.top(-shift),
                                        Side::Above => element.top(shift),
                                        Side::Right => element.left(-shift),
                                    }
                                },
                            )
                            .into_any_element(),
                    ),
                    target,
                    place,
                })
                // 消失期间不再响应点击
                .children(gone.then(|| div().absolute().top_0().left_0().size_full().occlude())),
        ),
    )
    .with_priority(20)
    .into_any_element()
}

/// 弹层距窗口边缘的最小距离
const MARGIN: f32 = 8.;

/// 按 Base UI 的规则摆放弹层的元素
pub struct Placed {
    child: Option<AnyElement>,
    target: Bounds<Pixels>,
    place: Place,
}

impl Placed {
    pub fn new(target: Bounds<Pixels>, place: Place, child: impl IntoElement) -> Self {
        Self { child: Some(child.into_any_element()), target, place }
    }

    /// 某一侧放下 `content` 时溢出的像素数，0 表示放得下
    fn overflow(&self, side: Side, left: bool, content: Size<Pixels>, view: Size<Pixels>) -> f32 {
        let gap = self.place.gap;
        let (t, margin) = (self.target, MARGIN);
        let over = |value: f32| value.max(0.);

        match (side, left) {
            (Side::Below, _) => over(f32::from(t.bottom()) + gap + f32::from(content.height) - (f32::from(view.height) - margin)),
            (Side::Above, _) => over(margin - (f32::from(t.top()) - gap - f32::from(content.height))),
            (Side::Right, false) => over(f32::from(t.right()) + gap + f32::from(content.width) - (f32::from(view.width) - margin)),
            (Side::Right, true) => over(margin - (f32::from(t.left()) - gap - f32::from(content.width))),
        }
    }

    /// 候选顺序：指定的一侧、对侧、右侧、左侧（放在右侧的弹层先试右侧再试左侧）；取第一个放得下的，都放不下取溢出最少的
    fn pick(&self, content: Size<Pixels>, view: Size<Pixels>) -> (Side, bool) {
        let mut candidates: Vec<(Side, bool)> = match self.place.side {
            Side::Below => vec![(Side::Below, false), (Side::Above, false), (Side::Right, false), (Side::Right, true)],
            Side::Above => vec![(Side::Above, false), (Side::Below, false), (Side::Right, false), (Side::Right, true)],
            Side::Right => vec![(Side::Right, false), (Side::Right, true), (Side::Below, false), (Side::Above, false)],
        };
        if !self.place.cross_axis {
            candidates.truncate(2);
        }

        candidates.iter().copied().find(|(side, left)| self.overflow(*side, *left, content, view) == 0.).unwrap_or_else(|| {
            candidates.sort_by(|a, b| self.overflow(a.0, a.1, content, view).total_cmp(&self.overflow(b.0, b.1, content, view)));
            candidates[0]
        })
    }

    fn origin(&self, side: Side, left: bool, content: Size<Pixels>, view: Size<Pixels>) -> Point<Pixels> {
        let gap = px(self.place.gap);
        let (t, margin) = (self.target, px(MARGIN));
        // 换到左右两侧后沿上沿对齐
        let end =
            self.place.align == Align::End && !(side == Side::Right && !matches!(self.place.side, Side::Right) && self.place.cross_axis);

        match (side, left) {
            (Side::Below, _) | (Side::Above, _) => {
                let mut x = px(self.place.align_offset) + if end { t.right() - content.width } else { t.left() };
                // 一端对齐放不下时改为另一端对齐
                if end && x < margin {
                    x = t.left();
                } else if !end && x + content.width > view.width - margin {
                    x = t.right() - content.width;
                }
                let x = x.min(view.width - margin - content.width).max(margin);
                let y = if side == Side::Below { t.bottom() + gap } else { t.top() - gap - content.height };

                point(x, y)
            }
            (Side::Right, _) => {
                let offset = px(self.place.align_offset);
                let mut y = if end { t.bottom() - content.height - offset } else { t.top() + offset };
                if self.place.flip_align && !end && y + content.height > view.height - margin {
                    // 放不下时改为末项对齐，偏移随之反向
                    y = t.bottom() - content.height - offset;
                }
                let y = y.min(view.height - margin - content.height).max(margin);
                let x = if left { t.left() - gap - content.width } else { t.right() + gap };

                point(x, y)
            }
        }
    }
}

impl Element for Placed {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let child = self.child.as_mut().expect("child").request_layout(window, cx);
        let style = Style { position: Position::Absolute, display: Display::Flex, ..Style::default() };

        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let content = window.layout_bounds(*child).size;
        let view = window.viewport_size();

        let chosen = self.pick(content, view);
        let origin = self.origin(chosen.0, chosen.1, content, view);
        let offset = point((origin.x - bounds.origin.x).round(), (origin.y - bounds.origin.y).round());

        window.with_element_offset(offset, |window| {
            if let Some(child) = &mut self.child {
                child.prepaint(window, cx);
            }
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

/// 列表行的触发元素位置：按行的键取，没有时新建
#[derive(Clone, Default)]
pub struct CellMap(Rc<std::cell::RefCell<std::collections::HashMap<String, BoundsCell>>>);

impl CellMap {
    pub fn get(&self, key: &str) -> BoundsCell {
        self.0.borrow_mut().entry(key.to_owned()).or_default().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Size<Pixels> = Size { width: px(1280.), height: px(800.) };

    fn placed(target: Bounds<Pixels>, place: Place) -> Placed {
        Placed { child: None, target, place }
    }

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
    }

    fn choose(placed: &Placed, content: Size<Pixels>) -> Point<Pixels> {
        let (side, left) = placed.pick(content, VIEW);

        placed.origin(side, left, content, VIEW)
    }

    #[::core::prelude::v1::test]
    fn below_end_aligns_the_right_edges() {
        let target = at(844., 172., 102., 36.);
        let origin = choose(&placed(target, Place::new(Side::Below, Align::End, 8.)), size(px(320.), px(176.)));

        assert_eq!((f32::from(origin.x), f32::from(origin.y)), (626., 216.));
    }

    #[::core::prelude::v1::test]
    fn flips_above_when_there_is_no_room_below() {
        let target = at(930., 480., 48., 28.);
        let origin = choose(&placed(target, Place::new(Side::Below, Align::End, 8.)), size(px(384.), px(344.)));

        assert_eq!((f32::from(origin.x), f32::from(origin.y)), (594., 128.));
    }

    #[::core::prelude::v1::test]
    fn falls_back_to_the_left_side_when_neither_vertical_side_fits() {
        let target = at(954., 374., 88., 36.);
        let content = size(px(384.), px(460.));
        let origin = placed(target, Place::new(Side::Below, Align::End, 8.));

        assert!(origin.overflow(Side::Below, false, content, VIEW) > 0.);
        assert!(origin.overflow(Side::Above, false, content, VIEW) > 0.);
        assert_eq!(origin.overflow(Side::Right, true, content, VIEW), 0.);
    }

    #[::core::prelude::v1::test]
    fn end_alignment_flips_to_start_when_it_would_leave_the_window() {
        let target = at(181., 754., 59., 32.);
        let origin = choose(&placed(target, Place::new(Side::Above, Align::End, 8.)), size(px(300.), px(250.)));

        assert_eq!(f32::from(origin.x), 181.);
    }

    #[::core::prelude::v1::test]
    fn menus_on_the_right_stay_inside_the_bottom_margin() {
        let target = at(8., 748., 169., 44.);
        let origin = choose(&placed(target, Place::new(Side::Right, Align::End, 8.).menu()), size(px(288.), px(412.)));

        assert_eq!((f32::from(origin.x), f32::from(origin.y)), (185., 380.));
    }

    #[::core::prelude::v1::test]
    fn submenus_flip_their_alignment_at_the_bottom() {
        let target = at(193., 650., 272., 36.);
        let origin = choose(&placed(target, Place::submenu()), size(px(196.), px(200.)));

        assert_eq!((f32::from(origin.x), f32::from(origin.y)), (469., 494.));
    }
}
