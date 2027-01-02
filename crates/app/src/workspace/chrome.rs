//! 窗口标题栏的部件：macOS 窗口按钮的位置与左侧留白、Windows 与 Linux 窗口按钮的占位、阶段页签；标题栏高 56，整行可拖动窗口

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::stages::Stage;
use crate::theme::{Palette, Typography};
use crate::ui::icon;
use crate::ui::motion::{cubic_out, tween};
use crate::ui::popup::BoundsCell;

/// 标题栏高度
pub const TITLE_BAR: f32 = 56.;

/// Windows 与 Linux 的窗口按钮占位：`w-36`
pub const WINDOW_CONTROLS: f32 = if cfg!(target_os = "macos") { 0.0 } else { 144.0 };

/// 从窗口左边缘开始的顶栏，左侧第一个元素距窗口左边缘的距离：macOS 上与窗口按钮相隔 16，系统全屏与其他平台为 12
pub fn lead(window: &Window) -> Pixels {
    px(if cfg!(target_os = "macos") && !window.is_fullscreen() { 96. } else { 12. })
}

/// macOS 窗口按钮的位置：`expansion` 为 0 时在收起的侧栏上方，与侧栏左右对齐；为 1 时在展开的侧栏或整屏界面的顶栏里
pub fn lights_at(expansion: f32) -> Point<Pixels> {
    point(px(8. + 12. * expansion), px(11. + 10. * expansion))
}

/// 专业剪辑的顶栏高 64，窗口按钮在其中垂直居中
pub const STUDIO_LIGHTS: Point<Pixels> = point(px(20.), px(25.));

/// 画布上的窗口按钮：剪辑台浮层打开时随 `shown` 从画布顶栏移到浮层顶栏，浮层距窗口边缘 12
pub fn canvas_lights(shown: f32) -> Point<Pixels> {
    point(px(20. + 12. * shown), px(21. + 16. * shown))
}

/// 位置变化时移动 macOS 窗口按钮
#[cfg(target_os = "macos")]
pub fn place_lights(at: Point<Pixels>, window: &Window) {
    thread_local!(static PLACED: std::cell::Cell<Option<Point<Pixels>>> = const { std::cell::Cell::new(None) });
    if PLACED.replace(Some(at)) != Some(at) {
        window.set_traffic_light_position(at);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn place_lights(_: Point<Pixels>, _: &Window) {}

/// Windows 与 Linux 窗口按钮的占位
pub fn window_controls() -> Div {
    div().w(px(WINDOW_CONTROLS)).h(px(1.)).flex_none()
}

/// 页面内容与侧栏、窗口边缘的距离，以及内容的最大宽度
pub const GUTTER: f32 = 40.;
pub const PAGE_WIDTH: f32 = 1680.;

/// 页面顶部的拖动条：高 44，右侧留出窗口按钮。macOS 由系统标题栏负责拖动，页面内容从窗口上沿开始
pub fn page_bar() -> Option<Div> {
    (WINDOW_CONTROLS > 0.).then(|| {
        div().h(px(44.)).flex_none().h_flex().window_control_area(WindowControlArea::Drag).child(div().flex_1()).child(window_controls())
    })
}

/// 页面内容的上边距
pub const PAGE_TOP: f32 = if WINDOW_CONTROLS > 0. { 8. } else { GUTTER };

/// 页面内容的宽度：窗口宽度减去侧栏与左右边距
pub fn page_width(window: &Window, cx: &App) -> f32 {
    (f32::from(window.viewport_size().width) - super::layout::Layout::get(cx).inset() - GUTTER * 2.).clamp(1., PAGE_WIDTH)
}

/// 标题栏右侧的阶段页签：选中底块在各项之间滑动，宽度随目标项变化
pub fn stage_tabs<V: 'static>(
    p: Palette,
    current: Stage,
    window: &mut Window,
    cx: &mut Context<V>,
    on_stage: impl Fn(&mut V, Stage, &mut Context<V>) + Clone + 'static,
) -> impl IntoElement {
    let cells = window.use_keyed_state("stage-tab-cells", cx, |_, _| Stage::ALL.map(|_| BoundsCell::default())).read(cx).clone();
    let index = Stage::ALL.iter().position(|stage| *stage == current).unwrap_or_default();
    let slot = tween(window, "stage-tab", index as f32, 320, cubic_out);
    let (fill, shadow) = (p.slider(), p.thumb());
    let thumb = {
        let cells = cells.clone();

        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (from, to) = (cells[slot.floor() as usize].get(), cells[(slot.ceil() as usize).min(cells.len() - 1)].get());
                let mix = |a: Pixels, b: Pixels| a + (b - a) * slot.fract();
                let bounds = Bounds::new(
                    point(mix(from.origin.x, to.origin.x), from.origin.y),
                    size(mix(from.size.width, to.size.width), from.size.height),
                );

                window.paint_drop_shadows(bounds, Corners::all(px(10.)), &shadow);
                window.paint_quad(gpui_kit::fill(bounds, fill).corner_radii(px(10.)));
            },
        )
        .absolute()
        .size_full()
    };

    div()
        .relative()
        .h(px(40.))
        .flex_none()
        .h_flex()
        .items_center()
        .gap(px(2.))
        .p(px(4.))
        .rounded(px(14.))
        .bg(p.surface_hover)
        .child(thumb)
        .children(Stage::ALL.into_iter().zip(cells).map(|(stage, cell)| {
            let active = stage == current;
            let on_stage = on_stage.clone();

            div()
                .id(SharedString::from(format!("stage-{}", stage.label_key())))
                .relative()
                .h(px(32.))
                .h_flex()
                .items_center()
                .gap(px(6.))
                .pl(px(10.))
                .pr(px(14.))
                .rounded(px(10.))
                .t_body()
                .cursor_pointer()
                .text_color(if active { p.primary } else { p.secondary })
                .hover(|tab| tab.text_color(p.primary))
                .child(cell.track())
                .child(icon(stage.icon(), 20, if active { p.primary } else { p.secondary }))
                .child(t(stage.label_key()))
                .on_click(cx.listener(move |this, _, _, cx| on_stage(this, stage, cx)))
        }))
}
