//! 画框底色位于节点下方，标签、折叠区和四角控制点位于上方

use super::*;
use crate::canvas::manage::grids::Grid;
use crate::ui::wash::Wash as _;
use gpui_kit::component::input::Input;

/// 标签的高度，以及与画框的距离
const LABEL: f32 = 28.;
const SPACE: f32 = 8.;
/// 四角控制点的边长与可点击范围
const HANDLE: f32 = 8.;
const REACH: f32 = 20.;
/// 右侧端口的直径
const PORT: f32 = 22.;

const CORNERS: [Corner; 4] = [
    Corner { left: true, top: true },
    Corner { left: false, top: true },
    Corner { left: true, top: false },
    Corner { left: false, top: false },
];

/// 画框的颜色，与云端的七种颜色依次对应
pub(in crate::canvas) fn frame_color(frame: &Value) -> Rgba {
    const COLORS: [u32; 7] = [0xA55341, 0x45708F, 0x4F7D5F, 0x7C6090, 0x94702F, 0x3F7F7F, 0x9E556C];
    rgb(COLORS[frame["color"].as_u64().unwrap_or_default() as usize % COLORS.len()])
}

fn radius(grid: bool, w: f32, h: f32) -> f32 {
    (if grid { 16_f32 } else { 24. }).min(w.min(h) * 0.12).max(1.)
}

impl Canvas {
    fn frame_press(&mut self, id: &str, part: Part, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.hand || self.space {
            return;
        }
        cx.stop_propagation();
        if self.drag.is_some() {
            return;
        }
        self.focus.focus(window, cx);
        self.panel = None;
        self.anchor = None;
        let Some(frame) = self.frames.iter().find(|f| key(f) == id) else { return };
        let editable = !self.read_only && self.realtime();
        if editable && event.click_count >= 2 && matches!(part, Part::Title | Part::Body) {
            if matches!(part, Part::Body) {
                self.fold_frame(id, false, cx);
            } else {
                self.rename_frame(id, window, cx);
            }
        } else if editable && !self.auto && frame["locked"] != true && self.frame_boxes.contains_key(id) {
            let start = self.local(event.position);
            let corner = if let Part::Corner(corner) = part { Some(corner) } else { None };
            self.drag = Some(Drag::Frame(FrameDrag::new(self, frame, start, corner)));
        } else {
            self.pick_frame(id, cx);
        }
        cx.notify();
    }

    pub(in crate::canvas) fn rename_frame(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self.frames.iter().find(|f| key(f) == id) else { return };
        let old = frame["title"].as_str().unwrap_or_default().to_owned();
        self.start_rename(Panel::Frame, id.to_owned(), old, window, cx);
    }

    pub(in crate::canvas) fn fold_frame(&mut self, id: &str, folded: bool, cx: &mut Context<Self>) {
        self.change(json!({"frames":[{"key":id,"collapsed":folded,"expect":{"collapsed":!folded}}]}), cx);
    }

    fn frame_area(&self, r: Rect) -> Div {
        let (x, y) = self.screen(r.x, r.y);
        div().absolute().left(px(x)).top(px(y)).w(px(r.w * self.scale)).h(px(r.h * self.scale))
    }

    // 拖动期间按松手时的归框规则标出成员即将移出的画框
    pub(in crate::canvas) fn leaving_frames(&self) -> HashSet<&str> {
        let mut leaving = HashSet::new();
        let Some(Drag::Move { original, offset: Some(_), .. }) = &self.drag else { return leaving };
        for id in original.keys() {
            let Some(node) = self.pending_move(id).or_else(|| self.node(id)) else { continue };
            let frame = frame_of(node);
            if !frame.is_empty() && !leaving.contains(frame) && self.boxes.get(id).is_some_and(|r| self.frame_at(*r) != Some(frame)) {
                leaving.insert(frame);
            }
        }
        leaving
    }

    pub(in crate::canvas) fn frame_backdrop(&self, frame: &Value, leaving: bool, p: Palette) -> Option<Div> {
        let id = key(frame);
        let r = *self.frame_boxes.get(id)?;
        let grid = self.grid(id).is_some() && frame["collapsed"] != true;
        let picked = self.manage.picked.as_deref() == Some(id);
        let color = frame_color(frame);
        let area = self.frame_area(r).rounded(px(radius(grid, r.w * self.scale, r.h * self.scale)));
        Some(
            match (grid, picked) {
                (true, true) => area.bg(p.surface).border_2().border_color(p.accent),
                (true, false) => area.bg(p.surface).border_1().border_color(p.border).shadow(p.node()),
                (false, _) => area.bg(color.opacity(if p.dark { 0.18 } else { 0.1 })).border_1().border_color(color.opacity(if picked {
                    0.7
                } else {
                    0.45
                })),
            }
            .when(leaving, |d| d.border_dashed()),
        )
    }

    /// 画框里可以一起作为参考的图片与视频，按从左到右、从上到下的顺序
    fn frame_sources(&self, id: &str) -> Vec<String> {
        let mut members = self.grid_members(id);
        members.retain(|id| self.node(id).is_some_and(|node| matches!(media(node), "image" | "video") && edit::can_feed(node)));
        members
    }

    /// 整组选中时右侧的「＋」，把框内的图片与视频一起作为参考来生成
    fn frame_port(&self, id: &str, r: Rect, p: Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if self.drag.is_some() || self.hand || self.space || self.commenting() || r.w * self.scale < 120. {
            return None;
        }
        let members = self.frame_sources(id);
        if members.is_empty() {
            return None;
        }
        let label = t_with("canvas.frames.branch", &[("count", members.len().to_string())]);
        Some(
            div()
                .id(SharedString::from(format!("frame-branch-{id}")))
                .absolute()
                .right(px(-PORT / 2.))
                .top(px((r.h * self.scale - PORT) / 2.))
                .size(px(PORT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.surface)
                .border_1()
                .border_color(p.accent)
                .wash(p.surface_hover)
                .cursor_pointer()
                .child(icon("plus", 14, p.accent))
                .tooltip(ui::tooltip::text(label))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let at = this.local(event.position());
                    this.branch_menu(members.clone(), at, false, Some(r), cx);
                })),
        )
    }

    /// 分镜组里还没有成员的格子，点击后在该格新建图片草稿
    fn frame_slots(&self, id: &str, grid: &Grid, r: Rect, count: usize, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let total = grid.columns * grid.rows_for(count);
        let fill = self.owner() && !self.read_only && !self.hand && !self.space && !self.commenting() && self.drag.is_none();
        (count..total)
            .map(|index| {
                let slot = grid.slot((0., 0.), index);
                let (w, h) = (slot.w * self.scale, slot.h * self.scale);
                let frame = id.to_owned();
                div()
                    .id(SharedString::from(format!("frame-slot-{index}")))
                    .absolute()
                    .left(px(slot.x * self.scale))
                    .top(px(slot.y * self.scale))
                    .w(px(w))
                    .h(px(h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12_f32.min(w.min(h) * 0.16)))
                    .bg(p.background)
                    .when(fill, |el| el.wash(p.surface_hover))
                    .child(icon("plus", 20_f32.min(w.min(h) * 0.4).max(1.) as u32, p.tertiary))
                    .when(fill, |d| {
                        d.cursor_pointer()
                            .tooltip(ui::tooltip::text(t("desktop.canvas.group.fill")))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| this.fill_cell(&frame, index, cx)))
                    })
                    .into_any_element()
            })
            .filter(|_| r.w > 0.)
            .collect()
    }

    fn corner_handle(&self, corner: Corner, picked: bool, color: Rgba) -> Div {
        let out = px(-REACH / 2.);
        div()
            .absolute()
            .map(|d| if corner.left { d.left(out) } else { d.right(out) })
            .map(|d| if corner.top { d.top(out) } else { d.bottom(out) })
            .size(px(REACH))
            .flex()
            .items_center()
            .justify_center()
            .cursor(if corner.left == corner.top { CursorStyle::ResizeUpLeftDownRight } else { CursorStyle::ResizeUpRightDownLeft })
            .when(picked, |d| d.child(div().size(px(HANDLE)).rounded(px(2.)).bg(color)))
    }

    pub(in crate::canvas) fn frame_surface(&self, f: &Value, count: usize, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let id = key(f);
        let r = *self.frame_boxes.get(id)?;
        let locked = f["locked"] == true;
        let folded = f["collapsed"] == true;
        let editable = !self.read_only && self.realtime();
        let free = editable && !locked && !self.auto;
        let picked = self.manage.picked.as_deref() == Some(id);
        let grid = self.grid(id).filter(|_| !folded);
        let color = frame_color(f);
        let name = f["title"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| t("canvas.frames.untitled"));
        let editor = self.manage.rename.as_ref().filter(|(panel, key, _)| *panel == Panel::Frame && key == id);
        let press = |part| {
            let id = id.to_owned();
            cx.listener(move |this, e: &MouseDownEvent, window, cx| this.frame_press(&id, part, e, window, cx))
        };
        let menu = || {
            let target = id.to_owned();
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if this.drag.is_some() || this.read_only || !this.realtime() {
                    return;
                }
                this.focus.focus(window, cx);
                this.pick_frame(&target, cx);
                this.frame_menu(&target, event.position, window, cx);
            })
        };
        let width = r.w * self.scale;
        let tone = match (grid.is_some(), picked) {
            (false, _) => rgb(0xFFFFFF),
            (true, true) => p.accent,
            (true, false) => p.primary,
        };
        let title = match editor {
            Some((_, _, input)) => div()
                .w(px(200.))
                .child(Input::new(input).appearance(false).bordered(false).px_0().text_color(p.primary))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.manage.rename = None;
                        this.focus.focus(window, cx);
                        cx.notify();
                    }
                })),
            None => div().min_w_0().truncate().child(name),
        };
        let header = div()
            .id(SharedString::from(format!("frame-{id}")))
            .absolute()
            .left(px(2.))
            .h_flex()
            .items_center()
            .h(px(LABEL))
            .gap(px(8.))
            .t_body_strong()
            .text_color(tone)
            .when(free, |h| h.cursor(CursorStyle::OpenHand))
            .on_mouse_down(MouseButton::Left, press(Part::Title))
            .when(editable, |h| h.on_mouse_down(MouseButton::Right, menu()));
        let header = if grid.is_some() {
            header
                .top(px(-LABEL - 4.))
                .right(px(2.))
                .when(picked, |h| h.font_weight(FontWeight::SEMIBOLD))
                .child(icon("film-strip", 16, if picked { p.accent } else { p.secondary }))
                .child(title)
                .when(locked, |h| h.child(icon("lock", 14, p.tertiary)))
                .child(div().flex_1())
                .when(width >= 220., |h| {
                    h.child(
                        div()
                            .flex_none()
                            .t_caption()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(p.secondary)
                            .child(t_with("canvas.frames.count", &[("count", count.to_string())])),
                    )
                })
        } else {
            header
                .top(px(-LABEL - SPACE))
                .max_w(px(width.clamp(96., 360.)))
                .px(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(color)
                .bg(if editor.is_some() { p.surface } else { color })
                .child(title)
                .when(locked, |h| h.child(icon("lock", 14, tone)))
        };
        let mut frame = self.frame_area(r);
        if let Some(grid) = grid {
            frame = frame.children(self.frame_slots(id, grid, r, count, p, cx));
        }
        frame = frame.child(header);
        if folded {
            frame = frame.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.secondary)
                    .t_body_strong()
                    .when(free, |d| d.cursor(CursorStyle::OpenHand))
                    .on_mouse_down(MouseButton::Left, press(Part::Body))
                    .when(editable, |d| d.on_mouse_down(MouseButton::Right, menu()))
                    .child(t_with("canvas.frames.count", &[("count", count.to_string())])),
            );
        } else if free {
            for edge in [
                div().left_0().right_0().top(px(-5.)).h(px(10.)),
                div().left_0().right_0().bottom(px(-5.)).h(px(10.)),
                div().top_0().bottom_0().left(px(-5.)).w(px(10.)),
                div().top_0().bottom_0().right(px(-5.)).w(px(10.)),
            ] {
                frame = frame.child(
                    edge.absolute()
                        .cursor(CursorStyle::OpenHand)
                        .on_mouse_down(MouseButton::Left, press(Part::Border))
                        .on_mouse_down(MouseButton::Right, menu()),
                );
            }
            if grid.is_none() {
                frame = frame.children(CORNERS.map(|corner| {
                    self.corner_handle(corner, picked, color)
                        .on_mouse_down(MouseButton::Left, press(Part::Corner(corner)))
                        .on_mouse_down(MouseButton::Right, menu())
                }));
            }
        }
        if picked && editable && !folded && self.owner() {
            frame = frame.children(self.frame_port(id, r, p, cx));
        }
        Some(frame)
    }
}

#[derive(Clone, Copy)]
enum Part {
    Title,
    Body,
    Border,
    Corner(Corner),
}
