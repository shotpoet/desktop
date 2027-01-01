//! 拖线经过卡片时的侧倾：靠近指针的一角向内收，离开后回正

use super::*;

/// 指针位于边缘时横向与纵向的收缩比例
const TURN: XY = (0.065, 0.025);

pub(in crate::canvas) struct Tilt {
    pub(super) node: String,
    /// 当前侧倾，横纵各为 -1 到 1
    pub(super) lean: XY,
    pub(super) snapped: bool,
    at: Instant,
}

impl Canvas {
    /// 每帧向目标侧倾靠拢，没有目标时回正后清除
    pub(super) fn lean_card(&mut self, aim: Option<&edges::Aim>, window: &mut Window, cx: &App) {
        let want = aim.filter(|aim| aim.verdict.is_ok() && !cx.reduce_motion()).and_then(|aim| {
            let Some(Drag::Wire { end, .. }) = &self.drag else { return None };
            let r = self.boxes.get(&aim.id)?;
            let lean = |at: f32, start: f32, side: f32| ((at - start) / side.max(1.) * 2. - 1.).clamp(-1., 1.);
            Some((aim, if aim.snapped { (0., 0.) } else { (lean(end.0, r.x, r.w), lean(end.1, r.y, r.h)) }))
        });
        if let Some((aim, _)) = &want
            && self.tilt.as_ref().is_none_or(|tilt| tilt.node != aim.id)
        {
            self.tilt = Some(Tilt { node: aim.id.clone(), lean: (0., 0.), snapped: aim.snapped, at: Instant::now() });
        }
        let Some(tilt) = &mut self.tilt else { return };
        let goal = want.as_ref().map_or((0., 0.), |(_, lean)| *lean);
        tilt.snapped = want.as_ref().is_some_and(|(aim, _)| aim.snapped);
        let step = 1. - (-tilt.at.elapsed().as_secs_f32().min(0.05) * 12.).exp();
        tilt.at = Instant::now();
        tilt.lean.0 += (goal.0 - tilt.lean.0) * step;
        tilt.lean.1 += (goal.1 - tilt.lean.1) * step;
        let moving = (goal.0 - tilt.lean.0).abs().max((goal.1 - tilt.lean.1).abs()) > 0.004;
        if moving {
            window.request_animation_frame();
        } else if want.is_none() {
            self.tilt = None;
        }
    }

    pub(super) fn card_tilt(&self, id: &str) -> Option<&Tilt> {
        self.tilt.as_ref().filter(|tilt| tilt.node == id)
    }
}

/// 侧倾后的卡面四角，相对卡片左上角；`limit` 为向内收的上限
pub(super) fn corners((w, h): XY, (nx, ny): XY, limit: f32) -> [XY; 4] {
    let reach = (w / 2.).max(h / 2.) * (TURN.0 * nx.abs() + TURN.1 * ny.abs());
    let soften = if reach > limit { limit / reach } else { 1. };
    [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(sx, sy): XY| {
        let scale = 1. - (TURN.0 * nx * sx + TURN.1 * ny * sy) * soften;
        (w / 2. + w / 2. * sx * scale, h / 2. + h / 2. * sy * scale)
    })
}

fn outline_path(origin: Point<Pixels>, corners: [XY; 4], radius: f32, mut path: PathBuilder) -> Option<Path> {
    let at = |(x, y): XY| origin + point(px(x), px(y));
    let toward = |from: XY, to: XY| {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dx.hypot(dy).max(1.);
        let step = radius.min(length / 2.) / length;
        (from.0 + dx * step, from.1 + dy * step)
    };
    for index in 0..4 {
        let (before, corner, after) = (corners[(index + 3) % 4], corners[index], corners[(index + 1) % 4]);
        let (enter, leave) = (toward(corner, before), toward(corner, after));
        if index == 0 {
            path.move_to(at(enter));
        } else {
            path.line_to(at(enter));
        }
        path.curve_to(at(leave), at(corner));
    }
    path.close();
    path.build().ok()
}

/// 侧倾的卡面底板，投影取自同尺寸的矩形
pub(super) fn face(size: XY, lean: XY, limit: f32, radius: f32, border: Rgba, p: Palette) -> Div {
    let quad = corners(size, lean, limit);
    div().absolute().inset_0().child(div().absolute().inset(px(8.)).rounded(px(radius)).bg(p.surface).shadow(p.maker())).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if let Some(path) = outline_path(bounds.origin, quad, radius, PathBuilder::fill()) {
                    window.paint_path(path, p.surface);
                }
                if let Some(path) = outline_path(bounds.origin, quad, radius, PathBuilder::stroke(px(1.))) {
                    window.paint_path(path, border);
                }
            },
        )
        .absolute()
        .size_full(),
    )
}
