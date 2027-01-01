//! 资产阶段共用的小部件：描边阴影、动画时钟、整窗图层、图标按钮、弹层外框

use std::{sync::OnceLock, time::Instant};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 资产类别
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Character,
    Scene,
    Prop,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Character, Kind::Scene, Kind::Prop];

    pub fn of(kind: &str) -> Kind {
        match kind {
            "scene" => Kind::Scene,
            "prop" => Kind::Prop,
            _ => Kind::Character,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Kind::Character => "character",
            Kind::Scene => "scene",
            Kind::Prop => "prop",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Kind::Character => "agent.assets.character",
            Kind::Scene => "agent.assets.scene",
            Kind::Prop => "agent.assets.prop",
        }
    }

    pub fn new_key(self) -> &'static str {
        match self {
            Kind::Character => "agent.assets.newCharacter",
            Kind::Scene => "agent.assets.newScene",
            Kind::Prop => "agent.assets.newProp",
        }
    }

    pub fn pending_key(self) -> &'static str {
        match self {
            Kind::Character => "agent.assets.pendingCharacter",
            Kind::Scene => "agent.assets.pendingScene",
            Kind::Prop => "agent.assets.pendingProp",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Kind::Character => "asset-character",
            Kind::Scene => "asset-scene",
            Kind::Prop => "asset-prop",
        }
    }

    /// 资产图的宽高比：角色 1:1，场景与道具 4:3
    pub fn aspect(self) -> f32 {
        match self {
            Kind::Character => 1.0,
            _ => 4.0 / 3.0,
        }
    }

    /// 生成中按进度 0-25、25-50、50-75、75-100 依次显示的阶段文案
    pub fn phases(self) -> [&'static str; 4] {
        match self {
            Kind::Character => [
                "agent.assets.phase.character.silhouette",
                "agent.assets.phase.character.face",
                "agent.assets.phase.character.costume",
                "agent.assets.phase.character.soul",
            ],
            Kind::Scene => [
                "agent.assets.phase.scene.horizon",
                "agent.assets.phase.scene.walls",
                "agent.assets.phase.scene.light",
                "agent.assets.phase.scene.dust",
            ],
            Kind::Prop => [
                "agent.assets.phase.prop.dark",
                "agent.assets.phase.prop.shape",
                "agent.assets.phase.prop.wear",
                "agent.assets.phase.prop.polish",
            ],
        }
    }
}

fn shadow(x: f32, y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow { color: rgba(color).into(), offset: point(px(x), px(y)), blur_radius: px(blur), spread_radius: px(spread), inset: false }
}

/// 描边：`--shadow-ring`
pub fn ring(p: Palette) -> Vec<BoxShadow> {
    if p.dark { vec![shadow(0., 0., 0., 1., 0xF1EEE714)] } else { vec![shadow(0., 0., 1., 0., 0x0000004D)] }
}

/// 动画时钟：自首次调用起的秒数
pub fn clock() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();

    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// 循环动画在周期内的进度，0 到 1
pub fn cycle(period: f64) -> f32 {
    ((clock() % period) / period) as f32
}

/// 带透明度的颜色
pub fn alpha(color: Rgba, value: f32) -> Hsla {
    let mut color = Hsla::from(color);
    color.a *= value;

    color
}

/// 整窗图层：盖住整个窗口，层内用 `div().absolute().size_full()` 等铺满；`priority` 越大越靠上
pub fn layer(window: &Window, priority: usize, child: impl IntoElement) -> impl IntoElement {
    let size = window.viewport_size();

    deferred(
        anchored()
            .position(point(px(0.), px(0.)))
            .anchor(Anchor::TopLeft)
            .child(div().w(size.width).h(size.height).relative().child(child)),
    )
    .with_priority(priority)
}

/// 36 的图标按钮：圆角 10、图标 20，悬停与展开时 `alpha1` 底
pub fn head_button(id: impl Into<ElementId>, name: &'static str, p: Palette, open: bool, disabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .when(open, |button| button.bg(p.alpha1))
        .when(!disabled, |button| button.cursor_pointer().hover(|hover| hover.bg(p.alpha1)))
        .opacity(if disabled { 0.4 } else { 1.0 })
        .child(icon(name, 20, if open { p.primary } else { p.secondary }))
}

/// 弹出层外框：圆角 20、`surface` 底、弹层阴影、内边距 8
pub fn popup(p: Palette) -> Div {
    div().v_flex().rounded(px(20.)).bg(p.surface).shadow(p.popover()).p(px(8.)).occlude()
}

/// 菜单项：高 36、圆角 12、左右内边距 8
pub fn menu_item(id: impl Into<ElementId>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .w_full()
        .flex_none()
        .h_flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(12.))
        .t_body()
        .text_color(p.primary)
        .cursor_pointer()
        .hover(|item| item.bg(p.surface_hover))
}

/// 菜单分隔线
pub fn separator(p: Palette) -> Div {
    div().h(px(1.)).w_full().flex_none().my(px(4.)).bg(p.alpha2)
}

/// 输入框与发送按钮：圆角 20、`surface` 底、弹层阴影
pub fn composer(
    p: Palette,
    input: &Entity<gpui_kit::component::input::InputState>,
    on_send: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    div()
        .v_flex()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(20.))
        .bg(p.surface)
        .shadow(p.popover())
        .occlude()
        .child(gpui_kit::component::input::Input::new(input).appearance(false).bordered(false).focus_bordered(false))
        .child(
            div().h_flex().justify_end().child(
                div()
                    .id("composer-send")
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(p.primary)
                    .cursor_pointer()
                    .child(icon("arrow-up", 20, p.inverse))
                    .on_click(move |_, window, cx| on_send(window, cx)),
            ),
        )
}

/// 确认框：宽 420，居中，遮罩 `overlay-image`；点击遮罩关闭
pub fn confirm(
    p: Palette,
    title: String,
    text: String,
    ok: String,
    danger: bool,
    on_ok: impl Fn(&mut App) + 'static,
    on_close: impl Fn(&mut App) + Clone + 'static,
) -> AnyElement {
    let close = on_close.clone();
    let outline = div()
        .id("confirm-cancel")
        .h(px(36.))
        .px_4()
        .flex()
        .items_center()
        .rounded(px(12.))
        .border_1()
        .border_color(p.border)
        .t_body_strong()
        .text_color(p.primary)
        .cursor_pointer()
        .hover(|hover| hover.border_color(p.border_strong))
        .child(crate::i18n::t("common.cancel"))
        .on_click({
            let close = on_close.clone();

            move |_, _, cx| close(cx)
        });
    let accept = div()
        .id("confirm-ok")
        .h(px(36.))
        .px_4()
        .flex()
        .items_center()
        .rounded(px(12.))
        .bg(if danger { p.warning } else { p.primary })
        .t_body_strong()
        .text_color(if danger { p.on_image } else { p.inverse })
        .cursor_pointer()
        .child(ok)
        .on_click(move |_, _, cx| on_ok(cx));

    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("confirm-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(p.overlay_image)
                .occlude()
                .on_click(move |_, _, cx| close(cx)),
        )
        .child(
            div()
                .relative()
                .w(px(420.))
                .v_flex()
                .p(px(32.))
                .rounded(px(20.))
                .bg(p.surface)
                .shadow(p.dialog())
                .occlude()
                .child(div().t_title().text_color(p.primary).child(title))
                .child(div().mt(px(12.)).t_body().text_color(p.secondary).child(text))
                .child(div().mt(px(32.)).h_flex().justify_end().gap(px(8.)).child(outline).child(accept)),
        )
        .into_any_element()
}

/// 对话框阴影：`--shadow-dialog`
pub fn shadow_dialog(p: Palette) -> Vec<BoxShadow> {
    p.dialog()
}
