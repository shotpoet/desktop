//! 跟随选区的多选工具栏

mod align;

use super::*;
pub(super) use align::{AlignmentMenu, Target};

const HEIGHT: f32 = 44.;
const SPACE: f32 = 12.;

fn action(window: &Window, id: &'static str, glyph: &'static str, label: String, p: Palette) -> (Stateful<Div>, f32) {
    let run = window.text_style().to_run(label.len());
    let width = f32::from(window.text_system().layout_line(label.clone(), px(14.), &[run], None).width).ceil() + 44.;
    let button = div()
        .id(id)
        .relative()
        .h_flex()
        .items_center()
        .flex_none()
        .h(px(36.))
        .w(px(width))
        .rounded(px(12.))
        .pl(px(8.))
        .gap(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .child(icon(glyph, 18, p.primary))
        .child(div().t_body().min_w_0().truncate().child(label.clone()))
        .tooltip(ui::tooltip::text(label));
    (button, width)
}

impl Canvas {
    fn selection_bounds(&self) -> Option<Rect> {
        if self.selected.len() < 2
            || self.read_only
            || self.drag.is_some()
            || self.tools.drag.is_some()
            || self.panel.is_some()
            || self.planning()
            || self.studio.active()
            || self.viewer.is_some()
            || self.cut.full()
            || self.closing
            || self.board.is_empty()
        {
            return None;
        }
        let r = self.selected.iter().filter_map(|id| self.boxes.get(id)).copied().reduce(Rect::union)?;
        let (x, y) = self.screen(r.x, r.y);
        let rect = Rect { x, y, w: r.w * self.scale, h: r.h * self.scale };
        rect.overlaps(Rect { x: 0., y: 0., w: self.size.0, h: self.size.1 }).then_some(rect)
    }

    fn selection_spot(&self, selected: Rect, width: f32) -> Rect {
        let left = if self.tools.pinned("left") { 68. } else { EDGE };
        let top = if self.tools.pinned("top") { 64. } else { TOP };
        let right = self.size.0 - self.hud_right();
        let bottom = self.size.1 - self.hud_bottom() - 52.;
        let w = width.min((right - left).max(1.));
        let x = between(selected.x + (selected.w - w) / 2., left, right - w);
        let y = between(selected.y + selected.h + SPACE, top, bottom - HEIGHT);
        let mut spot = Rect { x, y, w, h: HEIGHT };
        let map = (self.tools.minimap && self.size.0 >= 768. && self.size.1 >= 308.).then_some(Rect {
            x: right - 200.,
            y: bottom - 128.,
            w: 200.,
            h: 128.,
        });
        let tools = self.tools.at.map(|_| {
            let bounds = self.tools.bounds.get();
            let (x, y) = self.local(bounds.origin);
            Rect { x, y, w: bounds.size.width.into(), h: bounds.size.height.into() }
        });
        for panel in [map, tools].into_iter().flatten() {
            if !spot.overlaps(panel) {
                continue;
            }
            if panel.x - SPACE - w >= left {
                spot.x = panel.x - SPACE - w;
            } else if panel.x + panel.w + SPACE + w <= right {
                spot.x = panel.x + panel.w + SPACE;
            } else if panel.y - SPACE - HEIGHT >= top {
                spot.y = panel.y - SPACE - HEIGHT;
            } else {
                spot.y = (panel.y + panel.h + SPACE).min(bottom - HEIGHT).max(top);
            }
        }
        spot
    }

    pub(in crate::canvas) fn selection_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.panel == Some(Panel::Selection) && self.selected.len() > 1 && !self.read_only && !self.auto {
            if self.tools.alignment_context.is_none() {
                self.tools.alignment_context = Some(Rc::new(self.alignment_targets()));
            }
        } else {
            self.tools.alignment_context = None;
        }
        let bounds = self.selection_bounds();
        if (bounds.is_none() || self.auto)
            && self.tools.aligning.take().is_some()
            && self.panel.is_none()
            && !self.planning()
            && !self.closing
            && self.viewer.is_none()
        {
            self.focus.focus(window, cx);
        }
        let bounds = bounds?;
        let p = cx.theme();
        let mut row = div()
            .id("selection-tools")
            .absolute()
            .h_flex()
            .items_center()
            .p(px(4.))
            .gap(px(2.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .overflow_x_scroll();
        let (group, mut width) = action(window, "selection-group", "group", t("canvas.menu.group"), p);
        width += 8.;
        let mut runs = 0;
        let mut members = false;
        for n in self.selected.iter().filter_map(|id| self.node(id)) {
            if n["kind"] != "draft" {
                members = true;
            } else if n["bypass"] != true {
                runs += 1;
            }
        }
        if self.owner() && runs > 0 {
            let label = t_with("canvas.menu.generateSelected", &[("count", runs.to_string())]);
            let (button, w) = action(window, "selection-run", "play", label, p);
            width += w + 2.;
            row = row.child(if self.busy {
                button.opacity(0.4).cursor_default()
            } else {
                button.on_click(cx.listener(|this, _, _, cx| this.request_run(cx)))
            });
        }
        if !self.auto {
            let anchor = BoundsCell::default();
            let (button, w) = action(window, "selection-align", "layout-free", t("canvas.tools.align"), p);
            width += w + 2.;
            row = row.child(if self.busy || self.movable_count() < 2 {
                button.opacity(0.4).cursor_default()
            } else {
                button.child(anchor.track()).on_click(cx.listener(move |this, _, window, cx| this.open_align(anchor.get(), window, cx)))
            });
        }
        row = row.child(if members && !self.busy {
            group.on_click(cx.listener(|this, _, _, cx| this.group(false, cx)))
        } else {
            group.opacity(0.4).cursor_default()
        });
        if self.owner() {
            let clips = self.clips().len();
            let label = t_with("canvas.menu.toTimeline", &[("count", clips.to_string())]);
            let cut = surface::named_tool("selection-cut", "agent-editing", label, false, p);
            let save = tool("selection-download", "download", "canvas.menu.downloadSelected", false, p);
            width += 83.;
            row = row
                .child(div().flex_none().w(px(1.)).h(px(20.)).mx(px(4.)).bg(p.border))
                .child(if clips > 0 {
                    cut.on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx)))
                } else {
                    cut.opacity(0.4).cursor_default()
                })
                .child(if self.can_download_selection() {
                    save.on_click(cx.listener(|this, _, _, cx| this.download_media(cx)))
                } else {
                    save.opacity(0.4).cursor_default()
                });
        }
        let spot = self.selection_spot(bounds, width);
        Some(row.left(px(spot.x)).top(px(spot.y)).w(px(spot.w)).h(px(spot.h)).children(self.align_popup(window, cx)).into_any_element())
    }
}
