//! 按所在框的大小与画面比例算出放到最大并保持比例的尺寸

use std::{cell::Cell, rc::Rc};

use gpui_kit::*;

/// 测量所在框的尺寸：框的尺寸变化时让视图重新渲染
#[derive(Clone, Default)]
pub struct Measure(Rc<Cell<Size<Pixels>>>);

impl Measure {
    pub fn size(&self) -> Size<Pixels> {
        self.0.get()
    }

    /// 铺满所在框的测量元素
    pub fn element(&self, view: EntityId) -> impl IntoElement {
        let cell = self.0.clone();

        canvas(
            move |bounds, _, cx| {
                if (cell.get().width - bounds.size.width).abs() > px(0.5) || (cell.get().height - bounds.size.height).abs() > px(0.5) {
                    cell.set(bounds.size);
                    cx.notify(view);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// 在框内按 `ratio`（宽比高）放到最大的尺寸
    pub fn fit(&self, ratio: f32) -> Size<Pixels> {
        let frame = self.size();
        let (width, height) = (f32::from(frame.width), f32::from(frame.height));

        if width <= 0. || height <= 0. {
            return size(px(0.), px(0.));
        }

        if width / height > ratio { size(px(height * ratio), px(height)) } else { size(px(width), px(width / ratio)) }
    }
}
