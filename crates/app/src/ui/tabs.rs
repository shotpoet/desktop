//! 页面顶部的衬线页签与分类胶囊，以及 36 见方的图标按钮；各处规格见 `DESIGN.md`

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};
use crate::ui::motion::{cubic_out, tween};
use crate::ui::popup::BoundsCell;
use crate::ui::{icon, tooltip};

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// 衬线页签：选中为 Bold，其余为 Regular，相隔 24
pub fn tabs(
    id: &'static str,
    labels: Vec<String>,
    selected: usize,
    cx: &App,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let p = cx.theme();
    let pick: Pick = Rc::new(on_pick);
    let single = labels.len() == 1;

    div().h(px(36.)).h_flex().items_center().gap(px(24.)).min_w_0().children(labels.into_iter().enumerate().map(|(index, label)| {
        let active = index == selected;
        let pick = pick.clone();

        div()
            .id((id, index))
            .flex_none()
            .whitespace_nowrap()
            .t_tab(active)
            .text_color(p.primary)
            .when(!single && !active, |tab| {
                tab.cursor_pointer().opacity(0.82).hover(|tab| tab.opacity(1.)).on_click(move |_, window, cx| pick(index, window, cx))
            })
            .child(label)
    }))
}

/// 分类胶囊的一项：`count` 显示在名称右侧
pub struct Chip {
    pub label: SharedString,
    pub count: Option<usize>,
}

/// 分类胶囊：高 36，选中底块滑到目标项
pub fn chips(
    id: &'static str,
    items: Vec<Chip>,
    selected: usize,
    window: &mut Window,
    cx: &mut App,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let p = cx.theme();
    let pick: Pick = Rc::new(on_pick);
    let cells = window.use_keyed_state((id, 0usize), cx, |_, _| Vec::<BoundsCell>::new());
    let cells = cells.update(cx, |cells, _| {
        cells.resize_with(items.len().max(cells.len()), BoundsCell::default);
        cells.clone()
    });
    let slot = tween(window, id, selected as f32, 320, cubic_out).clamp(0., items.len().saturating_sub(1) as f32);
    let fill = p.surface_pressed;
    let thumb = {
        let cells = cells.clone();

        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (from, to) = (cells[slot.floor() as usize].get(), cells[slot.ceil() as usize].get());
                let mix = |a: Pixels, b: Pixels| a + (b - a) * slot.fract();
                let bounds = Bounds::new(
                    point(mix(from.origin.x, to.origin.x), from.origin.y),
                    size(mix(from.size.width, to.size.width), from.size.height),
                );
                window.paint_quad(gpui_kit::fill(bounds, fill).corner_radii(px(18.)));
            },
        )
        .absolute()
        .size_full()
    };

    div().relative().h(px(36.)).h_flex().items_center().gap(px(1.)).min_w_0().child(thumb).children(
        items.into_iter().zip(cells).enumerate().map(|(index, (item, cell))| {
            let active = index == selected;
            let pick = pick.clone();

            div()
                .id((id, index + 1))
                .relative()
                .h(px(36.))
                .flex_none()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .rounded(px(18.))
                .t_body()
                .text_color(if active { p.primary } else { p.secondary })
                .whitespace_nowrap()
                .child(cell.track())
                .when(!active, |chip| {
                    chip.cursor_pointer().hover(|chip| chip.bg(p.alpha1)).on_click(move |_, window, cx| pick(index, window, cx))
                })
                .child(item.label)
                .children(item.count.map(|count| div().text_color(p.tertiary).child(count.to_string())))
        }),
    )
}

/// 36 见方、圆角 12 的图标按钮
pub fn icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    tip: impl Into<SharedString>,
    active: bool,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let p = cx.theme();

    div()
        .id(id)
        .relative()
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .cursor_pointer()
        .when(active, |button| button.bg(p.surface_hover))
        .hover(|button| button.bg(p.surface_hover))
        .active(|button| button.bg(p.surface_pressed))
        .child(icon(name, 20, if active { p.primary } else { p.secondary }))
        .when(!active, |button| button.tooltip(tooltip::text(tip.into())))
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// 空态插画：文件夹、资产票与咖啡杯
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Art {
    Folio,
    Ticket,
    Coffee,
}

/// 空态：线描插画与一行说明，居中
pub fn empty(art: Art, text: impl Into<SharedString>, cx: &App) -> Div {
    let p = cx.theme();
    let tone = if p.dark { "dark" } else { "light" };
    let (name, size, gap) = match art {
        Art::Folio => ("folio", (154., 122.), 12.),
        Art::Ticket => ("ticket", (152., 113.), 15.),
        Art::Coffee => ("coffee", (105., 102.), 25.),
    };

    div()
        .v_flex()
        .items_center()
        .gap(px(gap))
        .child(img(format!("illustrations/{name}-{tone}.webp")).w(px(size.0)).h(px(size.1)).object_fit(ObjectFit::Contain).when(
            art == Art::Coffee,
            // 杯把在右侧，杯身与文字对齐
            |art| art.ml(px(14.)),
        ))
        .child(div().t_body().text_color(p.primary).child(text.into()))
}
