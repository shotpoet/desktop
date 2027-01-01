//! 对话栏共用的小部件：转圈、按钮、菜单、提示与缩略图

use std::{rc::Rc, sync::Arc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::AgentSkill;

use crate::store::{AppStore, assets::thumb as thumb_url};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

/// 悬停大图的最大边长
const PREVIEW: f32 = 200.;

pub fn alpha(color: Rgba, value: f32) -> Hsla {
    let color: Hsla = color.into();

    color.opacity(value)
}

/// 当前会话的上下文用量，尚未运行时隐藏
pub fn context_usage(percent: u8, p: Palette) -> Option<Stateful<Div>> {
    if percent == 0 {
        return None;
    }
    let percent = percent.min(100);
    let label = crate::i18n::t_with("agent.composer.context", &[("percent", percent.to_string())]);
    let note = crate::i18n::t("agent.composer.contextNote");
    let color = if percent > 80 { p.accent } else { p.tertiary };
    let ring = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            for (value, color) in [(100, p.border), (percent, color)] {
                let mut path = PathBuilder::stroke(px(2.));
                let steps = usize::from(value).div_ceil(2);
                for i in 0..=steps {
                    let a = std::f32::consts::TAU * f32::from(value) * i as f32 / (100. * steps as f32);
                    let point = point(center.x + px(7. * a.sin()), center.y - px(7. * a.cos()));
                    if i == 0 {
                        path.move_to(point);
                    } else {
                        path.line_to(point);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    );
    Some(
        div()
            .id("agent-context-usage")
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(ring.size(px(20.)))
            .tooltip(crate::ui::tooltip::detail(label, note)),
    )
}

/// 生成中的不定型进度环：`accent` 弧线持续旋转
pub fn spinner(id: impl Into<ElementId>, size: f32, color: Rgba) -> impl IntoElement {
    svg().path("icons/progress-ring.svg").size(px(size)).flex_none().text_color(color).with_animation(
        id,
        Animation::new(Duration::from_millis(900)).repeat(),
        |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
    )
}

/// 淡入：150ms，元素以同一个 `id` 再次渲染时不重播；`id` 变化（如展开状态变化）时重新播放
pub fn fade_in<E: IntoElement + Styled + 'static>(element: E, id: impl Into<ElementId>) -> impl IntoElement {
    element.with_animation(id, Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()), |element, delta| {
        element.opacity(delta)
    })
}

/// 持续的明暗起伏：用在「正在……」这类工作中的文字上，近似旧界面的扫光
pub fn pulse<E: IntoElement + Styled + 'static>(element: E, id: impl Into<ElementId>) -> impl IntoElement {
    element.with_animation(id, Animation::new(Duration::from_millis(1600)).repeat(), |element, delta| {
        element.opacity(0.55 + 0.45 * (delta * std::f32::consts::TAU).cos().abs())
    })
}

/// 悬停提示
pub trait Tip: Sized {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}

impl Tip for Stateful<Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();

        self.tooltip(crate::ui::tooltip::text(text))
    }
}

/// 卡片里的主按钮：`accent` 底、高 36；不可用时底色为 `disabled`
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base =
        div().id(id).h(px(36.)).px(px(16.)).flex().items_center().justify_center().rounded(px(12.)).t_body_strong().text_color(p.inverse);

    if enabled {
        base.bg(p.accent).cursor_pointer().hover(|s| s.opacity(0.92)).child(label.into())
    } else {
        base.bg(p.disabled).child(label.into())
    }
}

/// 卡片底部的黑色实心按钮：`primary` 底、`surface` 字
pub fn solid_button(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(36.))
        .min_w_0()
        .px(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .rounded(px(12.))
        .t_body_strong()
        .text_color(p.surface)
        .bg(p.primary);

    if enabled { base.cursor_pointer().hover(|s| s.opacity(0.9)) } else { base.opacity(0.4) }
}

/// 卡片底部的描边按钮：`surface` 底加 1px 描边、`secondary` 字
pub fn outline_button(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(36.))
        .min_w_0()
        .px(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .rounded(px(12.))
        .t_body_strong()
        .text_color(p.secondary)
        .bg(p.surface)
        .border_1()
        .border_color(p.alpha2);

    if enabled { base.cursor_pointer().hover(|s| s.bg(p.surface_hover).text_color(p.primary)) } else { base.opacity(0.5) }
}

/// 卡片里无底色的次按钮：悬停为 `alpha1` 底
pub fn quiet_button(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(36.))
        .px(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .rounded(px(12.))
        .t_body_strong()
        .text_color(p.secondary);

    if enabled { base.cursor_pointer().hover(|s| s.bg(p.alpha1).text_color(p.primary)) } else { base.opacity(0.5) }
}

/// 模型的厂商图标：读到前与没有厂商图标时按类型使用通用图标
pub fn model_icon(store: &crate::store::AppStore, model: &str, kind: &str, size: f32, p: Palette) -> AnyElement {
    match store.model_icon(model, p.dark) {
        Some(image) => img(ImageSource::Image(image)).size(px(size)).flex_none().object_fit(ObjectFit::Contain).into_any_element(),
        None => icon(if kind == "video" { "type-video" } else { "image-sparkle" }, size as u32, p.secondary).into_any_element(),
    }
}

/// 模型菜单的一行：模型图标、名称、标注与右侧的对勾；`enabled` 为假时置灰、不可选
pub fn model_row(
    id: impl Into<ElementId>,
    leading: AnyElement,
    label: String,
    trail: Option<String>,
    selected: bool,
    enabled: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(12.))
        .t_body()
        .text_color(if enabled { p.primary } else { p.disabled })
        .when(selected, |s| s.bg(p.surface_hover))
        .when(enabled, |s| s.cursor_pointer().hover(|s| s.bg(p.surface_hover)))
        .child(leading)
        .child(div().min_w_0().flex_1().truncate().child(label))
        .children(trail.map(|trail| div().flex_none().t_caption().text_color(p.secondary).child(trail)))
        .child(div().size(px(16.)).flex_none().when(selected, |s| s.child(icon("check", 16, p.accent))))
}

/// 弹出层：`surface` 底、圆角 20、弹层阴影、内边距 8
pub fn popup(p: Palette) -> Div {
    div().v_flex().p(px(8.)).rounded(px(20.)).bg(p.surface).shadow(p.popover()).occlude()
}

/// 菜单项：高 36、圆角 12、图标与文字相隔 8，悬停 `surface_hover`
pub fn menu_item(id: impl Into<ElementId>, name: Option<&'static str>, label: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(12.))
        .t_body()
        .text_color(p.primary)
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .when_some(name, |item, name| item.child(icon(name, 20, p.primary)))
        .child(div().min_w_0().flex_1().truncate().child(label.into()))
}

/// 技能菜单：宽 288、最高 360，每项为名称与至多两行的说明；选中已选的技能时取消选择
pub fn skill_menu(
    skills: &[AgentSkill],
    selected: Option<&str>,
    p: Palette,
    on_pick: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
) -> Div {
    let on_pick = Rc::new(on_pick);

    popup(p).w(px(288.)).max_h(px(360.)).child(
        div()
            .id("skills-list")
            .v_flex()
            .overflow_y_scroll()
            .when(skills.is_empty(), |s| {
                s.child(div().px(px(8.)).py(px(8.)).t_body().text_color(p.tertiary).child(crate::i18n::t("agent.composer.noSkills")))
            })
            .children(skills.iter().map(|skill| {
                let selected = selected == Some(skill.key.as_str());
                let key = skill.key.clone();
                let on_pick = on_pick.clone();

                div()
                    .id(SharedString::from(format!("skill-{}", skill.key)))
                    .flex_none()
                    .h_flex()
                    .items_start()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(8.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.surface_hover))
                    .child(div().mt(px(1.)).child(icon("skill", 20, p.secondary)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .child(div().t_body().text_color(p.primary).truncate().child(skill.name.clone()))
                            .when(!skill.description.is_empty(), |s| {
                                s.child(div().mt(px(2.)).t_caption().text_color(p.tertiary).line_clamp(2).child(skill.description.clone()))
                            }),
                    )
                    .when(selected, |s| s.child(icon("check", 16, p.accent)))
                    .on_click(move |_, window, cx| on_pick((!selected).then(|| key.clone()), window, cx))
            })),
    )
}

/// 技能标签：高 24、强调色淡底，图标后接技能名称
pub fn skill_chip(name: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .h(px(24.))
        .max_w_full()
        .h_flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(8.))
        .bg(alpha(p.accent, 0.08))
        .pl(px(6.))
        .pr(px(8.))
        .t_caption()
        .text_color(p.accent)
        .child(icon("skill", 16, p.accent))
        .child(div().min_w_0().truncate().child(name.into()))
}

pub fn menu_separator(p: Palette) -> Div {
    div().h(px(1.)).mx(px(8.)).my(px(8.)).bg(p.surface_hover)
}

/// 点击弹层之外关闭：铺满窗口的透明遮挡层
#[derive(IntoElement)]
pub struct Backdrop {
    id: &'static str,
    on_close: crate::ui::WindowCallback,
}

pub fn backdrop(id: &'static str, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Backdrop {
    Backdrop { id, on_close: Rc::new(on_close) }
}

impl RenderOnce for Backdrop {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let (size, on_close) = (window.viewport_size(), self.on_close);

        deferred(
            anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(
                div()
                    .id(self.id)
                    .w(size.width)
                    .h(size.height)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| on_close(window, cx)),
            ),
        )
        .with_priority(1)
    }
}

/// 缩略图：读到前与没有图时为底色加图标
pub fn thumb(image: Option<Arc<Image>>, width: Pixels, height: Pixels, radius: f32, fallback: &str, p: Palette) -> Div {
    let frame = div()
        .w(width)
        .h(height)
        .flex_none()
        .rounded(px(radius))
        .overflow_hidden()
        .bg(p.surface_hover)
        .flex()
        .items_center()
        .justify_center();

    match image {
        Some(image) => frame.child(img(ImageSource::Image(image)).w(width).h(height).object_fit(ObjectFit::Cover)),
        None => frame.child(icon(fallback, 16, p.tertiary)),
    }
}

/// 复制到剪贴板
pub fn copy_text(text: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
}

/// 悬停大图的来源：已解码的图、视频首帧，或站点上的图片地址
#[derive(Clone)]
pub enum Large {
    Image(Arc<Image>),
    Frame(Arc<RenderImage>),
    Path(String),
}

struct Preview {
    store: Entity<AppStore>,
    image: Large,
    _loaded: Subscription,
}

impl Preview {
    /// 图片地址去掉缩略参数后的原图地址
    fn original(path: &str) -> &str {
        path.split_once("?w=").map_or(path, |(url, _)| url)
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let image = match &self.image {
            Large::Image(image) => Some(image.clone()),
            Large::Path(path) => {
                let store = self.store.read(cx);
                store.image(&thumb_url(Self::original(path), PREVIEW as u32 * 2)).or_else(|| store.image(path))
            }
            Large::Frame(_) => None,
        };
        let frame = match (&self.image, image) {
            (Large::Frame(frame), _) => Some(frame.clone()),
            (_, Some(image)) => image.use_render_image(window, cx),
            _ => None,
        };
        let content = match frame {
            Some(frame) => {
                let size = frame.size(0);
                let (w, h) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
                let scale = (PREVIEW / w.max(h)).min(1.);
                img(frame).w(px(w * scale)).h(px(h * scale)).rounded(px(12.)).into_any_element()
            }
            None => div().size(px(120.)).rounded(px(12.)).bg(p.surface_hover).into_any_element(),
        };

        div().p(px(4.)).rounded(px(16.)).bg(p.surface).shadow(p.popover()).child(content)
    }
}

/// 悬停时显示大图：按原比例放进 200 x 200，读到前先用已有的缩略图
pub fn preview(store: Entity<AppStore>, image: Large) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        if let Large::Path(path) = &image {
            let path = thumb_url(Preview::original(path), PREVIEW as u32 * 2);
            store.update(cx, |store, cx| store.ensure_images(vec![path], cx));
        }
        let (store, image) = (store.clone(), image.clone());

        cx.new(|cx| Preview { _loaded: cx.observe(&store, |_, _, cx| cx.notify()), store, image }).into()
    }
}
