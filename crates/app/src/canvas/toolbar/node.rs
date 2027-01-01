//! 选中单个节点时位于标题上方的工具条

use super::*;
use crate::canvas::media::Asset;

pub(super) const HEIGHT: f32 = 40.;
/// 工具条与标题行的间距
const SPACE: f32 = 12.;
const BUTTON: f32 = 32.;
/// 分隔线连同两侧留白
const RULE: f32 = 9.;

type Run = Rc<dyn Fn(&mut Canvas, Bounds<Pixels>, &mut Window, &mut Context<Canvas>)>;

pub(in crate::canvas) struct BarButton {
    pub(in crate::canvas) id: &'static str,
    pub(in crate::canvas) glyph: Option<&'static str>,
    pub(in crate::canvas) label: String,
    /// 只显示图标
    pub(in crate::canvas) icon_only: bool,
    /// 点击后展开菜单，右侧显示箭头
    pub(in crate::canvas) menu: bool,
    pub(in crate::canvas) accent: bool,
    /// 主要操作，深色底
    pub(in crate::canvas) primary: bool,
    /// 开关处于打开状态
    pub(in crate::canvas) checked: bool,
    /// 以色点代替图标
    pub(in crate::canvas) dot: Option<Rgba>,
    pub(in crate::canvas) disabled: bool,
    /// 其他弹层以这个按钮定位
    pub(in crate::canvas) anchor: Option<BoundsCell>,
    pub(in crate::canvas) run: Run,
}

impl BarButton {
    pub(in crate::canvas) fn new(
        id: &'static str,
        glyph: &'static str,
        label: String,
        run: impl Fn(&mut Canvas, Bounds<Pixels>, &mut Window, &mut Context<Canvas>) + 'static,
    ) -> Self {
        Self {
            id,
            glyph: Some(glyph),
            label,
            icon_only: false,
            menu: false,
            accent: false,
            primary: false,
            checked: false,
            dot: None,
            disabled: false,
            anchor: None,
            run: Rc::new(run),
        }
    }

    fn width(&self, compact: bool, window: &Window) -> f32 {
        if self.icon_only || (compact && self.glyph.is_some()) {
            return BUTTON + if self.menu { 20. } else { 0. };
        }
        let run = window.text_style().to_run(self.label.len());
        let text = f32::from(window.text_system().layout_line(self.label.clone(), px(14.), &[run], None).width).ceil();
        text + if self.glyph.is_some() { 34. } else { 12. } + if self.menu { 30. } else { 12. }
    }

    fn view(self, width: f32, compact: bool, hint: bool, p: Palette, cx: &Context<Canvas>) -> Stateful<Div> {
        let bare = self.icon_only || (compact && self.glyph.is_some());
        let color = if self.accent {
            p.accent
        } else if self.primary {
            p.inverse
        } else {
            p.primary
        };
        let (primary, checked) = (self.primary, self.checked);
        let anchor = BoundsCell::default();
        let at = anchor.clone();
        let run = self.run;
        div()
            .id(self.id)
            .relative()
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(BUTTON))
            .w(px(width))
            .rounded(px(8.))
            .pl(px(if bare {
                6.
            } else if self.glyph.is_some() {
                8.
            } else {
                12.
            }))
            .gap(px(6.))
            .child(anchor.track())
            .children(self.anchor.as_ref().map(BoundsCell::track))
            .when(primary, |d| d.bg(p.primary))
            .when(checked, |d| d.bg(p.surface_hover))
            .map(|d| match self.dot {
                Some(dot) => d.child(div().size(px(20.)).flex_none().rounded_full().bg(dot)),
                None => d.children(self.glyph.map(|glyph| icon(glyph, 20, color))),
            })
            .when(!bare, |d| d.child(div().flex_none().t_body().text_color(color).child(self.label.clone())))
            .when(self.menu, |d| d.child(icon("chevron-down", 16, color)))
            .when(bare && hint, |d| d.tooltip(ui::tooltip::text(self.label)))
            .when(self.disabled, |d| d.opacity(0.42))
            .when(!self.disabled, |d| {
                d.cursor_pointer().hover(|d| if primary { d.opacity(0.88) } else { d.bg(p.surface_hover) }).on_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() <= 1 {
                            run(this, at.get(), window, cx);
                        }
                    },
                ))
            })
    }
}

impl Canvas {
    /// 可以显示悬浮工具的单个选中节点，返回卡面在屏幕上的位置
    pub(in crate::canvas) fn single_card(&self) -> Option<(&Value, Rect)> {
        let [id] = self.selected.as_slice() else { return None };
        if self.frame_picked()
            || self.drag.is_some()
            || self.tools.drag.is_some()
            || self.planning()
            || self.studio.active()
            || self.viewer.is_some()
            || self.cut.full()
            || self.closing
            || self.hand
            || self.space
            || self.commenting()
            || self.board.is_empty()
        {
            return None;
        }
        let node = self.node(id)?;
        let r = self.boxes.get(id)?;
        let (x, y) = self.screen(r.x, r.y);
        let rect = Rect { x, y, w: r.w * self.scale, h: r.h * self.scale };
        rect.overlaps(Rect { x: 0., y: 0., w: self.size.0, h: self.size.1 }).then_some((node, rect))
    }

    fn node_buttons(&self, node: &Value, cx: &Context<Self>) -> Vec<Vec<BarButton>> {
        let id = key(node).to_owned();
        let mut groups = vec![];
        if let Some(asset) = Asset::selected(self).filter(|asset| asset.node == id) {
            if self.agent_enabled(cx) {
                let mut agent = BarButton::new("node-agent", "assistant", t("desktop.canvas.agent"), |this, _, _, cx| {
                    if !this.chat_open {
                        this.toggle_assistant(cx);
                    }
                });
                agent.accent = true;
                groups.push(vec![agent]);
            }
            if self.can_regenerate(node) {
                let again = BarButton::new("node-regenerate", "retry", t("desktop.canvas.maker.regenerate"), move |this, _, window, cx| {
                    this.toggle_maker(&id, window, cx);
                });
                match groups.last_mut() {
                    Some(group) => group.push(again),
                    None => groups.push(vec![again]),
                }
            }
            let mut tools = self.output_buttons(node, &asset, cx);
            if let Some(tail) = tools.last_mut() {
                let mut copy = BarButton::new("node-copy", "copy", t("canvas.menu.copy"), |this, _, _, cx| this.copy_selection(cx));
                copy.icon_only = true;
                tail.insert(tail.len().min(1), copy);
            }
            groups.extend(tools);
        } else if node["cut"].is_object() {
            let mut open = BarButton::new("node-open-cut", "scissors", t("canvas.cut.open"), move |this, _, window, cx| {
                this.open_cut_node(&id, window, cx);
            });
            open.disabled = !self.realtime();
            groups.push(vec![open]);
        } else if node["kind"] == "tool" {
            groups.push(vec![BarButton::new("node-open-director", "director", t("canvas.director.open"), move |this, _, _, cx| {
                this.open_director(id.clone(), cx);
            })]);
        } else if matches!(media(node), "text" | "script") {
            groups.extend(self.text_buttons(node));
        }
        groups.retain(|group| !group.is_empty());
        groups
    }

    pub(in crate::canvas) fn node_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.owner() || self.read_only || self.panel.is_some_and(|panel| !matches!(panel, Panel::Selection | Panel::Menu)) {
            return None;
        }
        let (node, card) = self.single_card()?;
        if self.renaming_node(node) || self.in_run(key(node)) || card.w < 52. {
            return None;
        }
        if let Some(bar) = self.writing_bar(card, window, cx) {
            return Some(bar);
        }
        let groups = self.node_buttons(node, cx);
        if groups.is_empty() {
            return None;
        }
        // 分镜组的成员没有标题，首行上方为组的标题
        let head = match self.grid_slot(node) {
            Some((grid, index)) if index < grid.columns => HEAD,
            _ => self.boxes.get(key(node)).map_or(0., |r| self.header_height(node, *r)),
        };
        let id = SharedString::from(format!("node-bar-{}", key(node)));
        Some(self.button_bar(id, groups, card, card.y - head - SPACE - HEIGHT, window, cx))
    }

    /// 水平居中于 `card` 的按钮条，放不下时只显示图标
    pub(super) fn button_bar(
        &self,
        id: SharedString,
        groups: Vec<Vec<BarButton>>,
        card: Rect,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = cx.theme();
        let area = self.overlay_area();
        let measure = |compact: bool| {
            let buttons: f32 = groups.iter().flatten().map(|button| button.width(compact, window) + 4.).sum();
            buttons + (groups.len() - 1) as f32 * (RULE + 4.) + 4.
        };
        let full = measure(false);
        let compact = full > area.w;
        let w = if compact { measure(true).min(area.w) } else { full };
        let x = between(card.x + (card.w - w) / 2., area.x, area.x + area.w - w);
        let y = between(y, frame::INSET, area.y + area.h - HEIGHT);
        let still = cx.reduce_motion();
        let mut row = div()
            .id("node-bar")
            .size_full()
            .h_flex()
            .items_center()
            .p(px(3.))
            .gap(px(4.))
            .rounded(px(12.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .shadow(p.node())
            .overflow_x_scroll();
        for (index, group) in groups.into_iter().enumerate() {
            if index > 0 {
                row = row
                    .child(div().flex_none().w(px(RULE)).h(px(16.)).flex().justify_center().child(div().w(px(1.)).h_full().bg(p.border)));
            }
            for button in group {
                let width = button.width(compact, window);
                // 菜单打开后不再显示名称提示
                row = row.child(button.view(width, compact, self.inspector.menu.is_none(), p, cx));
            }
        }
        let bar = div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(HEIGHT)).occlude().child(row);
        if still {
            bar.into_any_element()
        } else {
            bar.with_animation(id, Animation::new(Duration::from_millis(260)), move |bar, t| {
                let t = ui::motion::cubic_out(t);
                bar.opacity(t).top(px(y + 8. * (1. - t)))
            })
            .into_any_element()
        }
    }
}
