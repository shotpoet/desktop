//! 弹层定位：弹出菜单、浮层与子菜单共用；弹层画在最上层，窗口大小的透明遮罩接收窗口内的按下并关闭弹层

use std::{cell::Cell, rc::Rc};

use gpui_kit::*;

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

        canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().size_full()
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
}

impl Place {
    pub const fn new(side: Side, align: Align, gap: f32) -> Self {
        Self { side, align, gap }
    }
}

/// 在触发元素的 `target` 旁显示 `child`；窗口内其他位置按下时调用 `on_dismiss`
pub fn popup(window: &Window, target: Bounds<Pixels>, place: Place, child: impl IntoElement, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let (anchor, corner, offset) = match (place.side, place.align) {
        (Side::Below, Align::Start) => (Anchor::TopLeft, Anchor::BottomLeft, point(px(0.), px(place.gap))),
        (Side::Below, Align::End) => (Anchor::TopRight, Anchor::BottomRight, point(px(0.), px(place.gap))),
        (Side::Above, Align::Start) => (Anchor::BottomLeft, Anchor::TopLeft, point(px(0.), px(-place.gap))),
        (Side::Above, Align::End) => (Anchor::BottomRight, Anchor::TopRight, point(px(0.), px(-place.gap))),
        (Side::Right, Align::Start) => (Anchor::TopLeft, Anchor::TopRight, point(px(place.gap), px(0.))),
        (Side::Right, Align::End) => (Anchor::BottomLeft, Anchor::BottomRight, point(px(place.gap), px(0.))),
    };
    let size = window.viewport_size();

    deferred(
        anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(
            div()
                .id("popup-backdrop")
                .w(size.width)
                .h(size.height)
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| on_dismiss(window, cx))
                .child(anchored().anchor(anchor).attach(target, corner).offset(offset).child(div().occlude().child(child))),
        ),
    )
    .with_priority(20)
}

/// 列表行的触发元素位置：按行的键取，没有时新建
#[derive(Clone, Default)]
pub struct CellMap(Rc<std::cell::RefCell<std::collections::HashMap<String, BoundsCell>>>);

impl CellMap {
    pub fn get(&self, key: &str) -> BoundsCell {
        self.0.borrow_mut().entry(key.to_owned()).or_default().clone()
    }
}
