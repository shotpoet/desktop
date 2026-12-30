//! 在列表、缩略图和浮动工具栏之外定位节点

use super::*;

const MARGIN: f32 = 16.;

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
        // 上传中的节点可以定位，等待上传结束后才能选中
        let Some(node) = self.boxes.get(&id).copied() else { return };
        self.close_storyboard();
        self.select(vec![id], cx);
        self.focus.focus(window, cx);
        if !quick {
            self.panel = Some(Panel::Nodes);
        }
        self.locate_node(node);
        self.viewport_changed(cx);
    }

    pub(in crate::canvas) fn locate_node(&mut self, node: Rect) {
        let mut areas = vec![self.overlay_area()];
        let list = (self.panel == Some(Panel::Nodes)).then(|| self.flyout_rect(Panel::Nodes));
        for cover in [list, self.map_bounds(), self.floating_tools(), self.group_cover()].into_iter().flatten() {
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
        if areas.is_empty() {
            self.panel = None;
            areas.push(self.overlay_area());
        }
        // 沿用当前缩放，移到最近的空处；所有空处都放不下时才缩小
        let (x, y) = self.screen(node.x, node.y);
        let (w, h) = (node.w * self.scale, node.h * self.scale);
        let shift = |area: &Rect| {
            let (left, right) = (area.x + MARGIN, area.x + area.w - MARGIN - w);
            let (top, bottom) = (area.y + MARGIN + HEAD, area.y + area.h - MARGIN - h);
            (left <= right && top <= bottom).then(|| (x.clamp(left, right) - x, y.clamp(top, bottom) - y))
        };
        if let Some((dx, dy)) = areas.iter().filter_map(shift).min_by(|a, b| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1))) {
            self.camera.0 += dx;
            self.camera.1 += dy;
            return;
        }
        let scale = |area: &Rect| ((area.w - MARGIN * 2.) / node.w).min((area.h - MARGIN * 2.) / (node.h + HEAD));
        let Some(area) = areas.into_iter().max_by(|a, b| scale(a).total_cmp(&scale(b))) else { return };
        self.scale = scale(&area).clamp(0.05, self.scale.max(0.05));
        self.camera = (
            area.x + area.w / 2. - (node.x + node.w / 2.) * self.scale,
            area.y + area.h / 2. - (node.y + (node.h - HEAD) / 2.) * self.scale,
        );
    }
}
