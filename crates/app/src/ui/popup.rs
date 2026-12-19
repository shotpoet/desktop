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
}

impl Place {
    pub const fn new(side: Side, align: Align, gap: f32) -> Self {
        Self { side, align, gap, cross_axis: true }
    }

    /// 菜单：只在指定的一侧与对侧之间选
    pub const fn menu(mut self) -> Self {
        self.cross_axis = false;
        self
    }
}

/// 在触发元素的 `target` 旁显示 `child`，位置规则同 Base UI 的弹层：优先放在 `place.side`，放不下时换到对侧，
/// 再放不下依次试右侧与左侧，都放不下取溢出最少的一侧；沿对齐方向的位置内缩到窗口边缘 16 以内。
/// 窗口内其他位置按下时调用 `on_dismiss`
pub fn popup(window: &Window, target: Bounds<Pixels>, place: Place, child: impl IntoElement, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let size = window.viewport_size();

    deferred(
        anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(
            div()
                .id("popup-backdrop")
                .w(size.width)
                .h(size.height)
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| on_dismiss(window, cx))
                .child(Placed { child: Some(div().occlude().child(child).into_any_element()), target, place }),
        ),
    )
    .with_priority(20)
}

/// 弹层距窗口边缘的最小距离
const MARGIN: f32 = 16.;

/// 按 Base UI 的规则摆放弹层的元素
struct Placed {
    child: Option<AnyElement>,
    target: Bounds<Pixels>,
    place: Place,
}

impl Placed {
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

    fn origin(&self, side: Side, left: bool, content: Size<Pixels>, view: Size<Pixels>) -> Point<Pixels> {
        let gap = px(self.place.gap);
        let (t, margin) = (self.target, px(MARGIN));
        // 换到左右两侧后沿上沿对齐
        let end = self.place.align == Align::End && !(side == Side::Right && !matches!(self.place.side, Side::Right) && self.place.cross_axis);

        match (side, left) {
            (Side::Below, _) | (Side::Above, _) => {
                let x = if end { t.right() - content.width } else { t.left() };
                let x = x.min(view.width - margin - content.width).max(margin);
                let y = if side == Side::Below { t.bottom() + gap } else { t.top() - gap - content.height };

                point(x, y)
            }
            (Side::Right, _) => {
                let y = if end { t.bottom() - content.height } else { t.top() };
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

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, LayoutId) {
        let child = self.child.as_mut().expect("child").request_layout(window, cx);
        let style = Style { position: Position::Absolute, display: Display::Flex, ..Style::default() };

        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, child: &mut LayoutId, window: &mut Window, cx: &mut App) {
        let content = window.layout_bounds(*child).size;
        let view = window.viewport_size();

        // 候选顺序：指定的一侧、对侧、右侧、左侧（放在右侧的弹层先试右侧再试左侧）
        let preferred = self.place.side;
        let mut candidates: Vec<(Side, bool)> = match preferred {
            Side::Below => vec![(Side::Below, false), (Side::Above, false), (Side::Right, false), (Side::Right, true)],
            Side::Above => vec![(Side::Above, false), (Side::Below, false), (Side::Right, false), (Side::Right, true)],
            Side::Right => vec![(Side::Right, false), (Side::Right, true), (Side::Below, false), (Side::Above, false)],
        };
        if !self.place.cross_axis {
            candidates.truncate(2);
        }
        let chosen = candidates.iter().copied().find(|(side, left)| self.overflow(*side, *left, content, view) == 0.).unwrap_or_else(|| {
            candidates.sort_by(|a, b| self.overflow(a.0, a.1, content, view).total_cmp(&self.overflow(b.0, b.1, content, view)));
            candidates[0]
        });
        let origin = self.origin(chosen.0, chosen.1, content, view);
        let offset = point((origin.x - bounds.origin.x).round(), (origin.y - bounds.origin.y).round());

        window.with_element_offset(offset, |window| {
            if let Some(child) = &mut self.child {
                child.prepaint(window, cx);
            }
        });
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut LayoutId, _: &mut (), window: &mut Window, cx: &mut App) {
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

/// 弹层在触发元素旁的位置：右侧弹出时按窗口边缘内缩 16，其他方向放不下时换到对侧
fn placed(anchor: Anchor, corner: Anchor, target: Bounds<Pixels>, offset: Point<Pixels>, place: Place, window_height: Pixels, child: impl IntoElement) -> Anchored {
    if place.side == Side::Right {
        let x = target.right() + offset.x;
        let y = if place.align == Align::End { target.bottom().min(window_height - px(16.)) } else { target.top() };

        return anchored().anchor(anchor).position(point(x, y)).snap_to_window_with_margin(px(16.)).child(child);
    }

    anchored().anchor(anchor).attach(target, corner).offset(offset).child(child)
}
