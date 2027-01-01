//! 素材选择弹窗：下划线页签、搜索框、图片网格与底部的取消、确认；风格、资产与画布的各素材库共用

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::dialog::{leave, modal};
use crate::ui::motion::{cubic_out, element_tween, tween};
use crate::ui::popup::BoundsCell;
use crate::ui::wash::Wash as _;
use crate::ui::{button, icon};

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// 弹窗内边距与网格间距
pub const INSET: f32 = 16.;
pub const GAP: f32 = 16.;

/// 下划线页签：高 32，选中为 Semibold，2px 下划线滑到目标页签
pub fn lined_tabs(
    id: &'static str,
    labels: Vec<String>,
    selected: usize,
    window: &mut Window,
    cx: &mut App,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let p = cx.theme();
    let pick: Pick = Rc::new(on_pick);
    let cells = window.use_keyed_state((id, 0usize), cx, |_, _| Vec::<BoundsCell>::new());
    let cells = cells.update(cx, |cells, _| {
        cells.resize_with(labels.len().max(cells.len()), BoundsCell::default);
        cells.clone()
    });
    let slot = tween(window, id, selected as f32, 320, cubic_out).clamp(0., labels.len().saturating_sub(1) as f32);
    let line = {
        let cells = cells.clone();

        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (from, to) = (cells[slot.floor() as usize].get(), cells[slot.ceil() as usize].get());
                let mix = |a: Pixels, b: Pixels| a + (b - a) * slot.fract();
                let bounds = Bounds::new(
                    point(mix(from.origin.x, to.origin.x), from.bottom() - px(2.)),
                    size(mix(from.size.width, to.size.width), px(2.)),
                );
                window.paint_quad(gpui_kit::fill(bounds, p.primary).corner_radii(px(1.)));
            },
        )
        .absolute()
        .size_full()
    };

    div().relative().h(px(32.)).h_flex().items_start().gap(px(16.)).min_w_0().child(line).children(
        labels.into_iter().zip(cells).enumerate().map(|(index, (label, cell))| {
            let active = index == selected;
            let pick = pick.clone();

            div()
                .id((id, index + 1))
                .relative()
                .h(px(32.))
                .flex_none()
                .pt(px(4.))
                .t_body()
                .whitespace_nowrap()
                .text_color(if active { p.primary } else { p.secondary })
                .when(active, |tab| tab.font_weight(FontWeight::SEMIBOLD))
                .when(!active, |tab| {
                    tab.cursor_pointer().hover(|tab| tab.text_color(p.primary)).on_click(move |_, window, cx| pick(index, window, cx))
                })
                .child(cell.track())
                .child(label)
        }),
    )
}

/// 弹窗里的搜索框：高 36、圆角 8、无描边
pub fn sunken_search(id: &'static str, state: &Entity<InputState>, width: Option<f32>, p: Palette) -> Stateful<Div> {
    let focus = state.clone();

    div()
        .id(id)
        .h(px(36.))
        .map(|field| match width {
            Some(width) => field.w(px(width)).flex_none(),
            None => field.w_full(),
        })
        .h_flex()
        .items_center()
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(8.))
        .bg(p.well())
        .t_body()
        .cursor(CursorStyle::IBeam)
        .wash(p.surface_hover)
        .on_click(move |_, window, cx| focus.update(cx, |state, cx| state.focus(window, cx)))
        .child(icon("search", 20, p.tertiary))
        .child(div().flex_1().min_w_0().ml(px(-2.)).child(Input::new(state).appearance(false).bordered(false).focus_bordered(false)))
}

/// 弹窗里的筛选按钮：高 36、圆角 8、无描边，右侧为展开箭头
pub fn dropdown(id: &'static str, label: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .h(px(36.))
        .h_flex()
        .items_center()
        .gap(px(6.))
        .pl(px(12.))
        .pr(px(8.))
        .rounded(px(8.))
        .bg(p.well())
        .t_body()
        .whitespace_nowrap()
        .cursor_pointer()
        .wash(p.surface_hover)
        .child(label.into())
        .child(icon("chevron-down", 16, p.primary))
}

/// 弹层里的搜索框：高 36、圆角 8、1px 描边
pub fn lined_search(id: &'static str, state: &Entity<InputState>, p: Palette) -> Stateful<Div> {
    sunken_search(id, state, None, p)
        .pl(px(7.))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .hover(|field| field.bg(p.surface).border_color(p.border_strong))
}

pub struct Sheet {
    size: (f32, f32),
    tabs: Vec<String>,
    tab: usize,
    on_tab: Pick,
    bar: Vec<AnyElement>,
    body: AnyElement,
    status: SharedString,
    ok: SharedString,
    ready: bool,
    on_ok: Act,
    on_close: Act,
    focus: FocusHandle,
    tall: bool,
}

impl Sheet {
    /// 弹窗的实际宽度，`wide` 为设计宽度
    pub fn width(window: &Window, wide: f32) -> f32 {
        (f32::from(window.viewport_size().width) - 32.).min(wide)
    }

    pub fn new(size: (f32, f32), focus: FocusHandle, body: impl IntoElement, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            size,
            tabs: Vec::new(),
            tab: 0,
            on_tab: Rc::new(|_, _, _| {}),
            bar: Vec::new(),
            body: body.into_any_element(),
            status: SharedString::default(),
            ok: t("common.confirm").into(),
            ready: true,
            on_ok: Rc::new(|_, _| {}),
            on_close: Rc::new(on_close),
            focus,
            tall: false,
        }
    }

    pub fn tabs(mut self, labels: Vec<String>, selected: usize, on_tab: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.tabs = labels;
        self.tab = selected;
        self.on_tab = Rc::new(on_tab);
        self
    }

    /// 官方素材库的页签行高 68，其余为 60
    pub fn tall(mut self, tall: bool) -> Self {
        self.tall = tall;
        self
    }

    /// 页签下方的一行：搜索框与筛选
    pub fn bar(mut self, items: Vec<AnyElement>) -> Self {
        self.bar = items;
        self
    }

    /// 底部左侧的选择情况
    pub fn status(mut self, status: impl Into<SharedString>) -> Self {
        self.status = status.into();
        self
    }

    pub fn ok(mut self, label: impl Into<SharedString>, ready: bool, on_ok: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.ok = label.into();
        self.ready = ready;
        self.on_ok = Rc::new(on_ok);
        self
    }

    pub fn show(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let p = cx.theme();
        let height = (f32::from(window.viewport_size().height) - 32.).min(self.size.1);
        let on_tab = self.on_tab;
        let tabs = lined_tabs("sheet-tabs", self.tabs, self.tab, window, cx, move |index, window, cx| on_tab(index, window, cx));
        let on_close = self.on_close;
        let close = Rc::new(move |window: &mut Window, cx: &mut App| {
            let on_close = on_close.clone();
            leave(window, cx, move |window, cx| on_close(window, cx));
        });
        let (cancel, escape, outside) = (close.clone(), close.clone(), close.clone());
        let ok = self.on_ok;

        let panel = div()
            .id("sheet")
            .track_focus(&self.focus)
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    escape(window, cx);
                }
            })
            .v_flex()
            .w(px(self.size.0))
            .h(px(height))
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.popover())
            .child(
                div()
                    .flex_none()
                    .h(px(if self.tall { 68. } else { 60. }))
                    .px(px(INSET))
                    .pt(px(12.))
                    .h_flex()
                    .items_start()
                    .justify_between()
                    .child(tabs)
                    .child(
                        div()
                            .id("sheet-close")
                            .mt(px(4.))
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .wash(p.surface_hover)
                            .child(icon("close", 16, p.primary))
                            .on_click(move |_, window, cx| close(window, cx)),
                    ),
            )
            .when(!self.bar.is_empty(), |panel| {
                panel.child(div().flex_none().px(px(INSET)).pb(px(INSET)).h_flex().items_center().gap(px(8.)).children(self.bar))
            })
            .child(div().id("sheet-body").flex_1().min_h_0().px(px(INSET)).pb(px(8.)).overflow_y_scroll().child(self.body))
            .child(
                div()
                    .flex_none()
                    .h(px(68.))
                    .px(px(INSET))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().pl(px(8.)).t_body().text_color(p.secondary).child(self.status))
                    .child(button::outline("sheet-cancel", t("common.cancel")).wide().on_click(move |_, window, cx| cancel(window, cx)))
                    .child(button::dark("sheet-ok", self.ok).wide().disabled(!self.ready).on_click(move |_, window, cx| {
                        let ok = ok.clone();
                        leave(window, cx, move |window, cx| ok(window, cx));
                    })),
            );

        modal(window, p, panel, move |window, cx| outside(window, cx))
    }
}

/// 图片格：圆角 12，选中时描黑边并显示勾选标记；`label` 在图片下方，`caption` 叠在图片左下角
pub struct Tile {
    id: SharedString,
    size: (f32, f32),
    picture: AnyElement,
    label: Option<SharedString>,
    title: Option<(SharedString, Option<SharedString>, f32)>,
    caption: Option<SharedString>,
    swatches: Option<[u32; 5]>,
    selected: bool,
    badge: Option<AnyElement>,
    corner: Option<AnyElement>,
}

impl Tile {
    pub fn new(id: impl Into<SharedString>, size: (f32, f32), picture: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            size,
            picture: picture.into_any_element(),
            label: None,
            title: None,
            caption: None,
            swatches: None,
            selected: false,
            badge: None,
            corner: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 图片下方的名称与说明，`gap` 为与图片的距离
    pub fn title(mut self, name: impl Into<SharedString>, note: Option<String>, gap: f32) -> Self {
        self.title = Some((name.into(), note.map(SharedString::from), gap));
        self
    }

    pub fn caption(mut self, caption: impl Into<SharedString>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// 图片右下角的五个色样
    pub fn swatches(mut self, colors: Option<[u32; 5]>) -> Self {
        self.swatches = colors;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 图片左下角的标记
    pub fn badge(mut self, badge: Option<impl IntoElement>) -> Self {
        self.badge = badge.map(IntoElement::into_any_element);
        self
    }

    /// 图片左上角的按钮
    pub fn corner(mut self, corner: impl IntoElement) -> Self {
        self.corner = Some(corner.into_any_element());
        self
    }

    /// `on_click` 的参数为连续点击的次数
    pub fn show(self, window: &mut Window, cx: &mut App, on_click: impl Fn(usize, &mut Window, &mut App) + 'static) -> Stateful<Div> {
        let p = cx.theme();
        let key = |part: &str| SharedString::from(format!("{}-{part}", self.id));
        let hovered = window.use_keyed_state(key("hover"), cx, |_, _| false);
        let over = *hovered.read(cx);
        let on = element_tween(window, cx, key("on"), if self.selected { 1. } else { 0. }, 220, cubic_out);
        let lift = element_tween(window, cx, key("lift"), if over { 1. } else { 0. }, 320, cubic_out);

        div()
            .id(self.id)
            .flex_none()
            .w(px(self.size.0))
            .v_flex()
            .gap(px(8.))
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w(px(self.size.0))
                    .h(px(self.size.1))
                    .rounded(px(12.))
                    .overflow_hidden()
                    .bg(p.surface_hover)
                    .child(self.picture)
                    .child(div().absolute().inset_0().rounded(px(12.)).bg(rgba(0xFFFFFF14)).opacity(lift))
                    .when_some(self.caption, |picture, caption| {
                        picture
                            .child(div().absolute().bottom_0().left_0().right_0().h(relative(0.5)).rounded_b(px(12.)).bg(linear_gradient(
                                180.,
                                linear_color_stop(rgba(0x00000000), 0.),
                                linear_color_stop(rgba(0x000000A6), 1.),
                            )))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(16.))
                                    .right(px(16.))
                                    .bottom(px(16. + 3. * lift))
                                    .truncate()
                                    .text_size(px(16.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xFFFFFF))
                                    .child(caption),
                            )
                    })
                    .children(self.swatches.map(|colors| {
                        div()
                            .absolute()
                            .right(px(16.))
                            .bottom(px(18. + 3. * lift))
                            .h_flex()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgba(0xFFFFFF42))
                            .children(colors.into_iter().enumerate().map(|(index, color)| {
                                div()
                                    .w(px(23.6))
                                    .h(px(18.))
                                    .bg(rgb(color))
                                    .when(index == 0, |cell| cell.rounded_l(px(7.)))
                                    .when(index == 4, |cell| cell.rounded_r(px(7.)))
                            }))
                    }))
                    .children(self.badge.map(|badge| div().absolute().left(px(8.)).bottom(px(8.)).child(badge)))
                    .children(self.corner.map(|corner| div().absolute().left(px(8.)).top(px(8.)).child(corner)))
                    .child(div().absolute().inset_0().rounded(px(12.)).border(px(4.)).border_color(p.surface).opacity(on))
                    .child(div().absolute().inset_0().rounded(px(12.)).border_2().border_color(p.primary).opacity(on))
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .right(px(8.))
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(p.primary)
                            .border_1()
                            .border_color(p.surface)
                            .opacity(on)
                            .child(icon("check", 14, p.inverse)),
                    ),
            )
            .children(self.label.map(|label| {
                div().w_full().truncate().text_center().text_size(px(13.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(label)
            }))
            .children(self.title.map(|(name, note, gap)| {
                div()
                    .w_full()
                    .v_flex()
                    .gap(px(4.))
                    .mt(px(gap - 8.))
                    .text_center()
                    .child(div().w_full().truncate().t_body().font_weight(FontWeight::MEDIUM).child(name))
                    .children(note.map(|note| div().w_full().truncate().t_caption().text_color(p.secondary).child(note)))
            }))
            .on_hover(move |over, _, cx| {
                hovered.update(cx, |state, cx| {
                    *state = *over;
                    cx.notify();
                })
            })
            .on_click(move |event, window, cx| on_click(event.click_count(), window, cx))
    }
}
