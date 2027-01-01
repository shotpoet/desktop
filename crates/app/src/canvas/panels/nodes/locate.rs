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

    fn uncovered(&self, area: Rect, list: Option<Rect>) -> Vec<Rect> {
        let mut areas = vec![area];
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
        areas
    }

    /// 取景优先使用整个画布，面板遮住节点时才在空余区域里居中
    pub(in crate::canvas) fn frame_camera(&self, rect: Rect, limit: f32) -> (XY, f32) {
        let mut area = self.overlay_area();
        let top = area.y.max(48.);
        area.h -= top - area.y;
        area.y = top;
        let scale = |a: &Rect| ((a.w - 2. * MARGIN) / rect.w).min((a.h - HEAD - 2. * MARGIN) / rect.h).clamp(0.05, limit);
        let centered = |a: Rect| {
            let z = scale(&a);
            let x = a.x + a.w * 0.5 - (rect.x + rect.w * 0.5) * z;
            let y = a.y + (a.h + HEAD) * 0.5 - (rect.y + rect.h * 0.5) * z;
            ((x, y), z)
        };
        let ((x, y), z) = centered(area);
        let covers = [self.map_bounds(), self.floating_tools(), self.group_cover()];
        let obscured = self.boxes.values().any(|r| {
            let card = Rect { x: x + r.x * z, y: y + r.y * z - HEAD, w: r.w * z, h: r.h * z + HEAD };
            rect.contains((r.x + r.w * 0.5, r.y + r.h * 0.5)) && covers.iter().flatten().any(|cover| cover.overlaps(card))
        });
        if !obscured {
            return ((x, y), z);
        }
        let best = self
            .uncovered(area, None)
            .into_iter()
            .max_by(|a, b| scale(a).total_cmp(&scale(b)).then_with(|| (a.w * a.h).total_cmp(&(b.w * b.h))));
        centered(best.unwrap_or(area))
    }

    pub(in crate::canvas) fn locate_node(&mut self, node: Rect) {
        let list = (self.panel == Some(Panel::Nodes)).then(|| self.flyout_rect(Panel::Nodes));
        let mut areas = self.uncovered(self.overlay_area(), list);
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
