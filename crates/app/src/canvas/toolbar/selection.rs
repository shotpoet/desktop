//! 跟随选区的多选工具栏

mod align;

use super::*;
pub(in crate::canvas) use align::Alignment;
pub(super) use align::{AlignmentMenu, Target};

const HEIGHT: f32 = 40.;
const SPACE: f32 = 12.;

fn action(window: &Window, id: &'static str, glyph: &'static str, label: String, p: Palette) -> (Stateful<Div>, f32) {
    let run = window.text_style().to_run(label.len());
    let width = f32::from(window.text_system().layout_line(label.clone(), px(14.), &[run], None).width).ceil() + 46.;
    let button = div()
        .id(id)
        .relative()
        .h_flex()
        .items_center()
        .flex_none()
        .h(px(32.))
        .w(px(width))
        .rounded(px(8.))
        .pl(px(8.))
        .gap(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .child(icon(glyph, 20, p.primary))
        .child(div().t_body().min_w_0().truncate().child(label.clone()))
        .tooltip(ui::tooltip::text(label));
    (button, width)
}

/// 只显示图标的按钮
fn glyph(id: &'static str, name: &'static str, label: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|d| d.bg(p.surface_hover))
        .child(icon(name, 20, p.primary))
        .tooltip(ui::tooltip::text(label))
}

impl Canvas {
    /// 拖动、全屏编辑或只读时不显示悬浮工具条
    pub(super) fn tools_hidden(&self) -> bool {
        self.read_only
            || self.drag.is_some()
            || self.tools.drag.is_some()
            || self.planning()
            || self.studio.active()
            || self.viewer.is_some()
            || self.cut.full()
            || self.closing
            || self.board.is_empty()
    }

    fn selection_bounds(&self) -> Option<Rect> {
        if self.selected.len() < 2 || self.frame_picked() || self.panel.is_some() || self.tools_hidden() {
            return None;
        }
        let r = self.selected.iter().filter_map(|id| self.boxes.get(id)).copied().reduce(Rect::union)?;
        let (x, y) = self.screen(r.x, r.y);
        let rect = Rect { x, y, w: r.w * self.scale, h: r.h * self.scale };
        rect.overlaps(Rect { x: 0., y: 0., w: self.size.0, h: self.size.1 }).then_some(rect)
    }

    fn selection_spot(&self, selected: Rect, width: f32) -> Rect {
        let area = self.overlay_area();
        let w = width.min(area.w);
        let x = between(selected.x + (selected.w - w) / 2., area.x, area.x + area.w - w);
        let below = selected.y + selected.h + SPACE;
        let above = selected.y - HEAD - HEIGHT - SPACE;
        let bottom = area.y + area.h - HEIGHT;
        let y = between(if below > bottom && above + SPACE >= area.y { above } else { below }, area.y, bottom);
        self.place_overlay(area, Rect { x, y, w, h: HEIGHT })
    }

    pub(in crate::canvas) fn selection_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.panel == Some(Panel::Selection) && self.selected.len() > 1 && !self.read_only && !self.auto {
            if self.tools.alignment_context.is_none() {
                self.tools.alignment_context = Some(Rc::new(self.alignment_targets(&self.selected)));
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
        let mut runs = 0;
        let mut members = false;
        for n in self.selected.iter().filter_map(|id| self.node(id)) {
            if n["kind"] != "draft" {
                members = true;
            } else if n["bypass"] != true {
                runs += 1;
            }
        }
        let (copy, copy_width) = action(window, "selection-copy", "copy", t("canvas.menu.copy"), p);
        let (group, group_width) = action(window, "selection-group", "layers", t("canvas.menu.group"), p);
        let (remove, remove_width) = action(window, "selection-remove", "delete", t("canvas.menu.delete"), p);
        let mut width = copy_width + group_width + remove_width + 16.;
        let mut row = div()
            .id("selection-tools")
            .absolute()
            .h_flex()
            .items_center()
            .p(px(3.))
            .gap(px(4.))
            .rounded(px(12.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .shadow(p.node())
            .occlude()
            .overflow_x_scroll()
            .child(copy.on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx))))
            .child(if members && !self.busy {
                group.on_click(cx.listener(|this, _, _, cx| this.group(false, cx)))
            } else {
                group.opacity(0.42).cursor_default()
            })
            .child(remove.on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.ask_remove(event.position(), window, cx))));
        let mut extras = vec![];
        if self.owner() && runs > 0 {
            let run = glyph("selection-run", "play", t_with("canvas.menu.generateSelected", &[("count", runs.to_string())]), p);
            extras.push(if self.busy {
                run.opacity(0.42).cursor_default()
            } else {
                run.on_click(cx.listener(|this, _, _, cx| this.request_run(cx)))
            });
        }
        if !self.auto && self.movable_count() >= 2 {
            let anchor = BoundsCell::default();
            let align = glyph("selection-align", "layout-free", t("canvas.tools.align"), p).child(anchor.track());
            extras.push(align.on_click(cx.listener(move |this, _, window, cx| this.open_align(anchor.get(), window, cx))));
        }
        let clips = if self.owner() { self.clips().len() } else { 0 };
        if clips > 0 {
            let cut = glyph("selection-cut", "scissors", crate::canvas::cut::label(clips, cx), p);
            extras.push(cut.on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx))));
        }
        if self.owner() && self.can_download_selection() {
            let save = glyph("selection-download", "download", t("canvas.menu.downloadSelected"), p);
            extras.push(save.on_click(cx.listener(|this, _, _, cx| this.download_media(cx))));
        }
        if !extras.is_empty() {
            width += 13. + extras.len() as f32 * 36.;
            row = row
                .child(div().flex_none().w(px(9.)).h(px(16.)).flex().justify_center().child(div().w(px(1.)).h_full().bg(p.border)))
                .children(extras);
        }
        let spot = self.selection_spot(bounds, width);
        Some(row.left(px(spot.x)).top(px(spot.y)).w(px(spot.w)).h(px(spot.h)).children(self.align_popup(window, cx)).into_any_element())
    }
}
