//! 按钮：次要、主要与危险三种，常规 36 高、圆角 12、左右 16，小号 28 高、圆角 9、左右 12；弹窗底部用 `wide`，圆角 8、左右 24；
//! 悬停与按下时底色逐级变化，各处规格见 `DESIGN.md`

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `surface_hover` 底色
    Outline,
    /// `primary` 底色，不可用时为 `disabled`
    Dark,
    /// 同 `Dark`
    Primary,
    /// `warning` 底色
    Danger,
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Btn {
    id: ElementId,
    kind: Kind,
    label: SharedString,
    small: bool,
    wide: bool,
    disabled: bool,
    dim: bool,
    icon: Option<&'static str>,
    min_width: Option<f32>,
    fill: bool,
    on_click: Option<Click>,
}

pub fn outline(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Btn {
    Btn::new(id, Kind::Outline, label)
}

pub fn dark(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Btn {
    Btn::new(id, Kind::Dark, label)
}

pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Btn {
    Btn::new(id, Kind::Primary, label)
}

pub fn danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Btn {
    Btn::new(id, Kind::Danger, label)
}

impl Btn {
    fn new(id: impl Into<ElementId>, kind: Kind, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            kind,
            label: label.into(),
            small: false,
            wide: false,
            disabled: false,
            dim: false,
            icon: None,
            min_width: None,
            fill: false,
            on_click: None,
        }
    }

    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// 弹窗底部的按钮
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 进行中：按钮淡化并不响应点击
    pub fn busy(mut self, busy: bool) -> Self {
        self.dim = busy;
        self.disabled |= busy;
        self
    }

    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    /// 撑满所在的列
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    pub fn min_w(mut self, width: f32) -> Self {
        self.min_width = Some(width);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Btn {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let kind = self.kind;
        let (background, color) = match self.kind {
            Kind::Outline => (p.surface_hover, p.primary),
            Kind::Dark | Kind::Primary => (if self.disabled && !self.dim { p.disabled } else { p.primary }, p.inverse),
            Kind::Danger => (p.warning, p.inverse),
        };
        let disabled = self.disabled;
        // 悬停与按下的底色：实色按钮向文字色靠近，次要按钮叠加浅色
        let tint = |amount: f32| {
            if kind == Kind::Outline { background.blend(p.primary.opacity(amount * 0.35)) } else { background.blend(color.opacity(amount)) }
        };
        let (hovered, pressed) = (tint(0.12), tint(0.22));
        let edge = self.icon.map_or(0., |_| if self.small { 2. } else { 4. });
        let (height, side, radius) = match (self.small, self.wide) {
            (true, _) => (28., 12., 9.),
            (_, true) => (36., 24., 8.),
            _ => (36., 16., 12.),
        };

        div()
            .id(self.id)
            .h(px(height))
            .pl(px(side - edge))
            .pr(px(side))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .rounded(px(radius))
            .whitespace_nowrap()
            .bg(background)
            .text_color(color)
            .when(self.small, |button| button.t_caption())
            .when(!self.small && kind == Kind::Outline, |button| button.t_body())
            .when(!self.small && kind != Kind::Outline, |button| button.t_body().font_weight(FontWeight::MEDIUM))
            .when(self.fill, |button| button.w_full())
            .when_some(self.min_width, |button, width| button.min_w(px(width)))
            .when(self.dim, |button| button.opacity(0.6))
            .when(disabled && !self.dim && matches!(kind, Kind::Outline | Kind::Danger), |button| button.opacity(0.42))
            .when(disabled, |button| button.cursor_default())
            .when(!disabled, |button| button.cursor_pointer().hover(move |style| style.bg(hovered)).active(move |style| style.bg(pressed)))
            .when_some(self.icon, |button, name| button.child(icon(name, if self.small { 16 } else { 20 }, color)))
            .child(self.label)
            .when_some(self.on_click.filter(|_| !disabled), |button, handler| {
                button.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}
