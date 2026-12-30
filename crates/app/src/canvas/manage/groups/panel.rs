//! 编组面板在可编辑画布上默认展开，展开状态只属于当前画布

use super::*;

const NARROW: f32 = 768.;
pub(super) const WIDTH: f32 = 240.;
const GAP: f32 = 8.;

impl Canvas {
    pub(in crate::canvas) fn groups_open(&self) -> bool {
        self.manage.groups_open.unwrap_or(!self.read_only)
    }

    fn group_flyout(&self) -> Option<Panel> {
        self.panel.filter(|p| matches!(p, Panel::Nodes | Panel::Library | Panel::Inputs | Panel::Replace | Panel::Templates))
    }

    pub(in crate::canvas) fn show_groups(&mut self) {
        self.manage.groups_open = Some(true);
        if self.group_flyout().is_none() || self.group_panel_rect().is_none() {
            self.panel = None;
            self.anchor = None;
        }
    }

    pub(in crate::canvas) fn dismiss_groups(&mut self) -> bool {
        if !self.groups_open() {
            return false;
        }
        self.manage.groups_open = Some(false);
        true
    }

    /// 窄画布上的编组面板盖住画面，按 Esc 或点空白处收起；宽画布上保持展开
    pub(in crate::canvas) fn dismiss_group_overlay(&mut self) -> bool {
        self.group_overlay() && self.dismiss_groups()
    }

    pub(in crate::canvas) fn group_overlay(&self) -> bool {
        self.size.0 < NARROW && self.group_panel_rect().is_some()
    }

    pub(in crate::canvas) fn toggle_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.groups_open() || self.group_flyout().is_some() && self.group_panel_rect().is_none() {
            self.show_groups();
        } else {
            self.dismiss_groups();
            if self.group_flyout().is_none() {
                self.panel = None;
                self.anchor = None;
            }
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::canvas) fn group_panel_rect(&self) -> Option<Rect> {
        if !self.groups_open() {
            return None;
        }
        let narrow = self.visible_size().0 < NARROW;
        let flyout = self.group_flyout();
        if narrow && (flyout.is_some() || self.comment_list_open()) {
            return None;
        }
        let area = self.overlay_area();
        let top = if narrow {
            area.y.max(64.)
        } else if self.owner() {
            if self.tools.pinned("top") { 112. } else { 60. }
        } else {
            area.y
        };
        let flyout = flyout.map(|panel| {
            let mut rect = self.flyout_rect(panel);
            rect.x = rect.x.min(self.visible_size().0 - rect.w - 14.).max(8.);
            rect.y = rect.y.min(self.size.1 - rect.h - 20.).max(8.);
            rect
        });
        let covers = [flyout, self.floating_tools(), self.map_bounds()];
        [WIDTH, 200., 160.].into_iter().filter(|w| *w <= area.w).find_map(|w| position(area, top, w, &covers))
    }

    pub(in crate::canvas) fn group_cover(&self) -> Option<Rect> {
        let mut rect = self.group_panel_rect()?;
        let height = f32::from(self.manage.group_bounds.get().size.height);
        if height > 0. {
            rect.h = rect.h.min(height);
        }
        Some(rect)
    }
}

// 先在右上方缩短面板，再尝试浮层左侧和下方，所有候选位置都避开其余浮层
fn position(area: Rect, top: f32, w: f32, covers: &[Option<Rect>]) -> Option<Rect> {
    let right = area.x + area.w - w;
    let bottom = area.y + area.h;
    let mut fallback = None;
    for y in std::iter::once(top).chain(covers.iter().flatten().map(|r| r.y + r.h + GAP).filter(|y| *y > top)) {
        for x in std::iter::once(right).chain(covers.iter().flatten().map(|r| r.x - GAP - w).filter(|x| *x >= area.x && *x < right)) {
            let mut place = Rect { x, y, w, h: bottom - y };
            for cover in covers.iter().flatten() {
                if place.overlaps(*cover) {
                    place.h = cover.y - GAP - y;
                }
            }
            if place.h >= 160. {
                return Some(place);
            }
            if place.h >= 90. && fallback.is_none() {
                fallback = Some(place);
            }
        }
    }
    fallback
}
