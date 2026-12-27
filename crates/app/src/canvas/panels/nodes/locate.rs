//! 在列表、缩略图和浮动工具栏之外定位节点

use super::*;

fn available(area: Rect, cover: Rect) -> [Rect; 4] {
    let right = cover.x + cover.w;
    let bottom = cover.y + cover.h;
    [
        Rect { w: cover.x - area.x, ..area },
        Rect { x: right, w: area.x + area.w - right, ..area },
        Rect { h: cover.y - area.y, ..area },
        Rect { y: bottom, h: area.y + area.h - bottom, ..area },
    ]
}

impl Canvas {
    pub(in crate::canvas) fn choose_match(&mut self, requested: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let quick = self.manage.list.quick;
        if self.panel != Some(Panel::Nodes) || self.denied || (requested.is_none() && (!quick || self.filter.read(cx).is_composing())) {
            return;
        }
        // 队友可能在按下与松开之间改名、隐藏或删除节点
        let Some(id) = self
            .matches(cx)
            .into_iter()
            .map(|item| key(item.node))
            .find(|id| requested.is_none_or(|wanted| *id == wanted))
            .map(str::to_owned)
        else {
            return;
        };
        self.select(vec![id], cx);
        self.focus.focus(window, cx);
        if !quick {
            self.panel = Some(Panel::Nodes);
        }
        let Some(node) = self.extent(true) else { return };
        let mut areas = vec![self.overlay_area()];
        let list = (!quick).then(|| self.flyout_rect(Panel::Nodes));
        for cover in [list, self.map_bounds(), self.floating_tools()].into_iter().flatten() {
            let mut free = Vec::new();
            for area in areas {
                if area.overlaps(cover) {
                    free.extend(available(area, cover).into_iter().filter(|r| r.w > 36. && r.h > 36.));
                } else {
                    free.push(area);
                }
            }
            areas = free;
        }
        let scale = |area: &Rect| ((area.w - 32.) / node.w).min((area.h - 32.) / (node.h + HEAD));
        if let Some(area) = areas.iter().max_by(|a, b| scale(a).total_cmp(&scale(b))) {
            self.scale = scale(area).clamp(0.05, 1.);
            self.camera = (
                area.x + area.w / 2. - (node.x + node.w / 2.) * self.scale,
                area.y + area.h / 2. - (node.y + (node.h - HEAD) / 2.) * self.scale,
            );
        } else {
            self.panel = None;
            self.fit(true);
        }
        self.viewport_changed(cx);
    }
}
