//! 视口尺寸和出片画幅独立。机位视角按框高换算，预览和手柄共用同一镜头

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Stage {
    pub width: f32,
    pub height: f32,
    ratio: f32,
}

impl Stage {
    pub(super) fn new(scene: &Value, width: f32, height: f32) -> Self {
        Self { width: width.max(1.), height: height.max(1.), ratio: aspect(scene) }
    }

    fn frame(self) -> (f32, f32) {
        let w = (self.width - 32.).min((self.height - 32.) * self.ratio).max(1.);
        (w.round(), (w / self.ratio).round().max(1.))
    }

    pub(super) fn inset(self) -> (f32, f32) {
        let edge = (self.width * 0.34).min(280.);
        let w = edge.min(edge.min(self.height * 0.34) * self.ratio);
        (w.round(), (w / self.ratio).round())
    }

    pub(super) fn lens(self, d: &Studio, at: &Value) -> Value {
        let mut key = at.clone();
        let fov = if d.free {
            45.
        } else {
            let angle = num(&active(&d.scene)["fov"]).clamp(1., 179.).to_radians() * 0.5;
            (angle.tan() * self.height / self.frame().1).atan().to_degrees() * 2.
        };
        key["fov"] = json!(fov);
        key
    }

    pub(super) fn mask(self, p: Palette) -> Div {
        let (w, h) = self.frame();
        let x = (self.width - w) * 0.5;
        let y = (self.height - h) * 0.5;
        let strip = |left, top, width, height| div().absolute().left(px(left)).top(px(top)).w(px(width)).h(px(height)).bg(p.overlay_image);
        div()
            .absolute()
            .inset_0()
            .child(strip(0., 0., self.width, y))
            .child(strip(0., y + h, self.width, y))
            .child(strip(0., y, x, h))
            .child(strip(x + w, y, x, h))
            .child(div().absolute().left(px(x - 1.)).top(px(y - 1.)).w(px(w + 2.)).h(px(h + 2.)).border_1().border_color(p.on_image))
    }
}
