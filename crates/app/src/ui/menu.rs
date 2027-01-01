//! 弹出菜单：36 高的菜单项，圆角 12、相邻项间距 1，分隔线、勾选项与悬停展开的子菜单；
//! 由 `MenuView` 实体持有子菜单的展开状态，点击菜单项后调用回调并发出 `MenuEvent::Dismiss`

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::popup::{BoundsCell, Place, Placed, leave, popup};
use crate::ui::wash::Wash as _;

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// 菜单项：`checked` 为 `Some` 时是单选项，右侧显示勾选标记（选中时）；`close` 为假时点击后菜单保持打开
#[derive(Clone)]
pub struct Item {
    pub icon: Option<&'static str>,
    /// 图标位置的自定义内容，如模型的厂商图标
    pub leading: Option<Rc<dyn Fn(Palette) -> AnyElement>>,
    pub label: SharedString,
    pub trail: Option<SharedString>,
    pub checked: Option<bool>,
    pub close: bool,
    pub disabled: bool,
    pub on_click: Option<Action>,
}

impl Item {
    pub fn new(label: impl Into<SharedString>, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            icon: None,
            leading: None,
            label: label.into(),
            trail: None,
            checked: None,
            close: true,
            disabled: false,
            on_click: Some(Rc::new(on_click)),
        }
    }

    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    pub fn leading(mut self, build: impl Fn(Palette) -> AnyElement + 'static) -> Self {
        self.leading = Some(Rc::new(build));
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
}

/// 自定义内容：参数为关闭菜单的回调
pub type Custom = Rc<dyn Fn(&mut Window, &mut App, Action) -> AnyElement>;

#[derive(Clone)]
pub enum Entry {
    Item(Item),
    Separator,
    /// 悬停展开的子菜单：`width` 为子菜单宽度
    Submenu {
        icon: Option<&'static str>,
        label: SharedString,
        trail: Option<SharedString>,
        width: f32,
        entries: Vec<Entry>,
    },
    Custom(Custom),
}

impl Entry {
    /// 分组标题
    pub fn head(label: impl Into<SharedString>) -> Self {
        let label = label.into();

        Entry::Custom(Rc::new(move |_, cx, _| {
            let p = cx.theme();

            div().h(px(32.)).px(px(8.)).flex().items_center().t_caption().text_color(p.tertiary).child(label.clone()).into_any_element()
        }))
    }
}

pub enum MenuEvent {
    Dismiss,
    /// 子菜单按左方向键，回到父菜单
    Back,
}

impl EventEmitter<MenuEvent> for MenuView {}

pub struct MenuView {
    entries: Vec<Entry>,
    width: f32,
    /// 展开的子菜单：条目序号、子菜单与订阅
    open: Option<(usize, Entity<MenuView>, Subscription)>,
    rows: Vec<BoundsCell>,
    max_height: Option<f32>,
    focus: Option<FocusHandle>,
    /// 键盘或指针高亮的项
    highlight: Option<usize>,
    nested: bool,
}

impl MenuView {
    pub fn new(entries: Vec<Entry>, width: f32) -> Self {
        let rows = entries.iter().map(|_| BoundsCell::default()).collect();

        Self { entries, width, open: None, rows, max_height: None, focus: None, highlight: None, nested: false }
    }

    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }

    /// 可用方向键到达的项
    fn selectable(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry, Entry::Submenu { .. }) || matches!(entry, Entry::Item(item) if !item.disabled))
            .map(|(index, _)| index)
            .collect()
    }

    fn key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let selectable = self.selectable();
        let position = self.highlight.and_then(|index| selectable.iter().position(|item| *item == index));

        match key {
            "escape" => self.dismiss(window, cx),
            "down" if !selectable.is_empty() => self.highlight = Some(selectable[position.map_or(0, |at| (at + 1) % selectable.len())]),
            "up" if !selectable.is_empty() => {
                self.highlight =
                    Some(selectable[position.map_or(selectable.len() - 1, |at| (at + selectable.len() - 1) % selectable.len())])
            }
            "home" if !selectable.is_empty() => self.highlight = Some(selectable[0]),
            "end" if !selectable.is_empty() => self.highlight = selectable.last().copied(),
            "left" if self.nested => cx.emit(MenuEvent::Back),
            "right" | "enter" | "space" => {
                match self.highlight.and_then(|index| self.entries.get(index).cloned().map(|entry| (index, entry))) {
                    Some((index, Entry::Submenu { .. })) => {
                        self.open = None;
                        self.open_submenu(index, cx);
                        self.focus = None;
                    }
                    Some((_, Entry::Item(item))) if key != "right" => {
                        self.choose(item, window, cx);
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        cx.notify();
    }

    /// 菜单淡出后执行菜单项并关闭；点击后保持打开的菜单项立即执行
    fn choose(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let action = item.on_click;

        if !item.close {
            window.defer(cx, move |window, cx| {
                if let Some(action) = action {
                    action(window, cx);
                }
            });
            return;
        }

        let view = cx.weak_entity();

        leave(window, cx, move |window, cx| {
            if let Some(action) = action {
                action(window, cx);
            }
            let _ = view.update(cx, |_, cx| cx.emit(MenuEvent::Dismiss));
        });
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();

        leave(window, cx, move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.emit(MenuEvent::Dismiss));
        });
    }

    fn open_submenu(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|(open, _, _)| *open == index) {
            return;
        }

        let Some(Entry::Submenu { entries, width, .. }) = self.entries.get(index) else { return };
        let nested = cx.new(|_| {
            let mut menu = MenuView::new(entries.clone(), *width);
            menu.nested = true;
            menu
        });
        let subscription = cx.subscribe(&nested, |this, _, event: &MenuEvent, cx| match event {
            MenuEvent::Dismiss => cx.emit(MenuEvent::Dismiss),
            MenuEvent::Back => {
                this.open = None;
                this.focus = None;
                cx.notify();
            }
        });

        self.open = Some((index, nested, subscription));
        cx.notify();
    }
}

/// 菜单项的行：高 36、圆角 12，悬停与高亮为 `surface_hover`
pub fn row(id: impl Into<ElementId>, p: Palette, highlighted: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex_none()
        .h_flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(12.))
        .t_body()
        .text_color(p.primary)
        .cursor_pointer()
        .when(highlighted, |row| row.bg(p.surface_hover))
        .wash(p.surface_hover)
}

/// 菜单卡片：圆角 20、`surface` 底色、弹层阴影，内边距 8
pub fn card(p: Palette) -> Div {
    div().v_flex().rounded(px(20.)).bg(p.surface).shadow(p.popover()).p(px(8.)).text_color(p.primary)
}

pub fn separator(p: Palette) -> impl IntoElement {
    div().mx(px(8.)).my(px(8.)).h(px(1.)).flex_none().bg(p.surface_hover)
}

impl Render for MenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        if self.focus.is_none() && self.open.is_none() {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            self.focus = Some(handle);
        }
        let dismiss: Action = {
            let view = cx.entity().downgrade();

            Rc::new(move |window, cx| {
                let _ = view.update(cx, |this, cx| this.dismiss(window, cx));
            })
        };
        let open_index = self.open.as_ref().map(|(index, _, _)| *index);
        let mut children: Vec<AnyElement> = Vec::new();
        // 菜单项之间相隔 1px，首项与分隔线后的项不留间距
        let mut spaced = false;

        for (index, entry) in self.entries.iter().enumerate() {
            let gap = spaced;
            spaced = !matches!(entry, Entry::Separator);

            match entry {
                Entry::Separator => children.push(separator(p).into_any_element()),
                Entry::Custom(build) => children.push(build(window, cx, dismiss.clone())),
                Entry::Item(item) => {
                    let item = item.clone();

                    children.push(
                        row(("menu-item", index), p, item.checked == Some(true) || self.highlight == Some(index))
                            .when(gap, |row| row.mt(px(1.)))
                            .when(item.disabled, |row| row.cursor_default().text_color(p.disabled))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered {
                                    this.highlight = Some(index);
                                    if this.open.is_some() {
                                        this.open = None;
                                        this.focus = None;
                                    }
                                    cx.notify();
                                }
                            }))
                            .when_some(item.icon, |row, name| row.child(icon(name, 20, if item.disabled { p.disabled } else { p.primary })))
                            .children(item.leading.as_ref().map(|build| build(p)))
                            .child(div().flex_1().min_w_0().truncate().child(item.label.clone()))
                            .when_some(item.trail.clone(), |row, text| row.child(div().t_caption().text_color(p.secondary).child(text)))
                            .when(item.checked == Some(true), |row| row.child(icon("check", 16, p.primary)))
                            .when(item.checked == Some(false), |row| row.child(div().size(px(16.))))
                            .when(!item.disabled, |row| {
                                row.on_click(cx.listener(move |this, _, window, cx| this.choose(item.clone(), window, cx)))
                            })
                            .into_any_element(),
                    );
                }
                Entry::Submenu { icon: name, label, trail, .. } => {
                    let cell = self.rows[index].clone();

                    children.push(
                        row(("menu-sub", index), p, open_index == Some(index) || self.highlight == Some(index))
                            .when(gap, |row| row.mt(px(1.)))
                            .relative()
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered {
                                    this.highlight = Some(index);
                                    this.open_submenu(index, cx);
                                }
                            }))
                            .child(cell.track())
                            .when_some(*name, |row, name| row.child(icon(name, 20, p.primary)))
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .child(
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .t_caption()
                                    .text_color(p.secondary)
                                    .when_some(trail.clone(), |row, text| row.child(text))
                                    .child(icon("chevron-right", 16, p.tertiary)),
                            )
                            .into_any_element(),
                    );
                }
            }
        }

        let nested = self.open.as_ref().map(|(index, view, _)| {
            let target = self.rows[*index].get();

            deferred(Placed::new(target, Place::submenu(), div().occlude().child(view.clone()))).with_priority(21)
        });
        let _ = window;

        div()
            .id("menu-card")
            .when_some(self.focus.as_ref(), |card, handle| card.track_focus(handle))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key(event.keystroke.key.as_str(), window, cx);
                cx.stop_propagation();
            }))
            .w(px(self.width))
            .child(match self.max_height {
                Some(height) => card(p)
                    .w_full()
                    .max_h(px(height))
                    .child(div().id("menu-list").v_flex().min_h_0().overflow_y_scroll().children(children)),
                None => card(p).w_full().children(children),
            })
            .children(nested)
    }
}

/// 以 `target` 为触发元素显示菜单
pub fn show(
    window: &mut Window,
    cx: &mut App,
    view: &Entity<MenuView>,
    target: Bounds<Pixels>,
    place: Place,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    popup(window, cx, target, place, view.clone(), on_dismiss)
}
