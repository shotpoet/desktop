//! 缩略导航图。一次拖动期间固定缩放和原点，松开后重新适应画布与视口

use super::*;

const WIDTH: f32 = 128.;
const HEIGHT: f32 = 96.;
const PAD: f32 = 8.;

#[derive(Clone, Copy)]
pub(super) struct Projection {
    left: f32,
    top: f32,
    x: f32,
    y: f32,
    scale: f32,
}

impl Projection {
    fn bounds(&self, r: Rect) -> Bounds<Pixels> {
        Bounds::new(
            point(px(self.x + r.x * self.scale), px(self.y + r.y * self.scale)),
            size(px((r.w * self.scale).max(2.)), px((r.h * self.scale).max(2.))),
        )
    }

    fn rect(&self, r: Rect) -> Div {
        let b = self.bounds(r);
        div().absolute().left(b.origin.x).top(b.origin.y).w(b.size.width).h(b.size.height)
    }

    pub(super) fn point(&self, (x, y): XY) -> Option<XY> {
        let (x, y) = (self.x + x * self.scale, self.y + y * self.scale);
        (x >= 3. && y >= 3. && x <= WIDTH - 3. && y <= HEIGHT - 3.).then_some((x, y))
    }
}

impl Canvas {
    pub(super) fn map_bounds(&self) -> Option<Rect> {
        let (w, h) = self.visible_size();
        if !self.tools.minimap || self.size.0 < 768. || w < WIDTH + 110. || h < HEIGHT + 180. {
            return None;
        }
        let y = h - HEIGHT - self.dock_bottom() - frame::DOCK_HEIGHT - 10.;
        // 工具栏较长时让到工具栏右侧
        let x = if self.tools.pinned("left") && self.toolbar_bottom() > y - 8. { toolbar::EDGE * 2. + self.tools.cross() } else { 12. };
        Some(Rect { x, y, w: WIDTH, h: HEIGHT })
    }

    pub(super) fn map_view(&self, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let bounds = self.map_bounds()?;
        let (w, h) = self.visible_size();
        let view = Rect { x: -self.camera.0 / self.scale, y: -self.camera.1 / self.scale, w: w / self.scale, h: h / self.scale };
        let projection = self.tools.map_drag.unwrap_or_else(|| {
            let rect = view.union(self.extent(false).unwrap_or(view));
            let scale = ((WIDTH - 2. * PAD) / rect.w).min((HEIGHT - 2. * PAD) / rect.h);
            Projection {
                left: bounds.x,
                top: bounds.y,
                x: (WIDTH - rect.w * scale) * 0.5 - rect.x * scale,
                y: (HEIGHT - rect.h * scale) * 0.5 - rect.y * scale,
                scale,
            }
        });
        let selected: HashSet<_> = self.selected.iter().map(String::as_str).collect();
        let mut map = div()
            .id("board-minimap")
            .absolute()
            .left(px(projection.left))
            .top(px(projection.top))
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(p.map())
            .occlude()
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.tools.map_drag.is_some() {
                    this.navigate_map(event.position, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if this.tools.map_drag.is_some() {
                        this.navigate_map(event.position, cx);
                        this.release_tools(cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.panel = None;
                    this.anchor = None;
                    this.tools.map_drag = Some(projection);
                    this.navigate_map(e.position, cx);
                    cx.stop_propagation();
                }),
            );
        for frame in &self.frames {
            if let Some(&bounds) = self.frame_boxes.get(key(frame)) {
                let color = live::group_color(frame["color"].as_u64().unwrap_or_default() as usize, p);
                map = map.child(
                    projection
                        .rect(bounds)
                        .rounded(px(2.))
                        .border_1()
                        .border_color(color.opacity(0.55))
                        .bg(color.opacity(if frame["collapsed"] == true { 0.25 } else { 0.08 })),
                );
            }
        }
        let mut marks = Vec::with_capacity(self.boxes.len());
        for node in &self.nodes {
            let id = key(node);
            if let Some(&r) = self.boxes.get(id) {
                let color = if selected.contains(id) {
                    p.accent
                } else if node["kind"] == "draft" {
                    p.border
                } else {
                    p.disabled
                };
                marks.push((projection.bounds(r), color));
            }
        }
        map = map.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for (mut rect, color) in marks {
                        rect.origin += bounds.origin;
                        window.paint_quad(fill(rect, color).corner_radii(px(1.)));
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        Some(
            map.child(projection.rect(view).bg(p.surface.opacity(0.72)).border_1().border_color(p.border_strong))
                .children(self.map_peers(projection, p, cx))
                .into_any_element(),
        )
    }

    pub(super) fn navigate_map(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(map) = self.tools.map_drag else { return };
        let (x, y) = self.local(position);
        let world = ((x - map.left - map.x) / map.scale, (y - map.top - map.y) / map.scale);
        self.center_map(world, cx);
    }

    pub(super) fn center_map(&mut self, world: XY, cx: &mut Context<Self>) {
        let (w, h) = self.visible_size();
        let next = (w * 0.5 - world.0 * self.scale, h * 0.5 - world.1 * self.scale);
        if self.camera != next {
            self.camera = next;
            self.viewport_changed(cx);
        }
    }
}
