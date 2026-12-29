//! 工具栏停靠、拖动与面板定位，位置只保存在本机

use super::*;
use crate::ui::popup::BoundsCell;
pub(super) mod arrange;
mod selection;

const EDGE: f32 = 16.;
const TOP: f32 = 12.;
const GAP: f32 = 8.;
const CROSS: f32 = 44.;

pub(super) struct Toolbar {
    pub(super) minimap: bool,
    pub(super) sound: bool,
    pub(super) enter_sends: bool,
    pub(super) enter_held: bool,
    pub(super) map_drag: Option<minimap::Projection>,
    pub(super) node_tools: HashMap<&'static str, arrange::Order>,
    arranging: Option<arrange::Dialog>,
    aligning: Option<selection::AlignmentMenu>,
    alignment_context: Option<Rc<Vec<selection::Target>>>,
    dock: &'static str,
    at: Option<XY>,
    drag: Option<(XY, XY)>,
    anchors: Vec<(Panel, BoundsCell)>,
    bounds: BoundsCell,
}

impl Toolbar {
    fn file() -> std::path::PathBuf {
        shotpoet_core::paths::data_dir().join("canvas-toolbar.json")
    }

    pub(super) fn load() -> Self {
        let state: Value = std::fs::read(Self::file()).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
        let dock = ["right", "top", "bottom"].into_iter().find(|v| state["dock"] == *v).unwrap_or("left");
        let at = serde_json::from_value::<XY>(state["at"].clone()).ok().filter(|(x, y)| x.is_finite() && y.is_finite());
        let anchors = [Panel::Add, Panel::Nodes, Panel::Library, Panel::Templates, Panel::Help, Panel::Dock]
            .into_iter()
            .map(|p| (p, BoundsCell::default()))
            .collect();
        Self {
            dock,
            at,
            anchors,
            drag: None,
            bounds: BoundsCell::default(),
            minimap: state["minimap"] != false,
            sound: state["sound"] != false,
            enter_sends: state["enterSends"] == true,
            enter_held: false,
            map_drag: None,
            node_tools: arrange::load(&state["nodeTools"]),
            arranging: None,
            aligning: None,
            alignment_context: None,
        }
    }

    pub(super) fn save(&self) {
        let file = Self::file();
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let state = json!({
            "dock":self.dock, "at":self.at, "minimap":self.minimap, "sound":self.sound,
            "enterSends":self.enter_sends, "nodeTools":self.node_tools,
        });
        let _ = std::fs::write(file, state.to_string());
    }

    fn vertical(&self) -> bool {
        matches!(self.dock, "left" | "right")
    }

    pub(super) fn pinned(&self, dock: &str) -> bool {
        self.dock == dock && self.at.is_none()
    }

    fn anchor(&self, panel: Panel) -> Option<&BoundsCell> {
        self.anchors.iter().find(|(kind, _)| *kind == panel).map(|(_, b)| b)
    }
}

fn between(n: f32, min: f32, max: f32) -> f32 {
    n.min(max).max(min).round()
}

impl Canvas {
    pub(super) fn hud_right(&self) -> f32 {
        if self.tools.pinned("right") { 68. } else { EDGE }
    }

    pub(super) fn hud_bottom(&self) -> f32 {
        if self.tools.pinned("bottom") { 68. } else { EDGE }
    }

    /// 双击放大到可见区域中央，避开停靠工具栏、节点标题和底部控件
    pub(super) fn focus_card(&mut self, rect: Rect, cx: &mut Context<Self>) {
        let (width, height) = self.visible_size();
        let left = if self.tools.pinned("left") { EDGE + CROSS + 16. } else { 40. };
        let right = if self.tools.pinned("right") { EDGE + CROSS + 16. } else { 40. };
        let top = if self.tools.pinned("top") { TOP + CROSS + HEAD + 8. } else { 80. };
        let bottom = if self.tools.pinned("bottom") { EDGE + CROSS + 72. } else { 80. };
        let scale = ((width - left - right) / rect.w).min((height - top - bottom) / rect.h).clamp(0.05, 2.);
        let x = width - rect.w * scale;
        let y = height - rect.h * scale;
        let camera =
            ((x / 2.).clamp(left, (x - right).max(left)) - rect.x * scale, (y / 2.).clamp(top, (y - bottom).max(top)) - rect.y * scale);
        self.viewport_changed(cx);
        let from = (self.camera, self.scale);
        if cx.reduce_motion() || from == (camera, scale) {
            (self.camera, self.scale) = (camera, scale);
        } else {
            self.focus_glide = Some(surface::Glide::new(from, (camera, scale)));
        }
    }

    /// 浮层避开停靠工具栏、属性面板和底部缩放按钮
    pub(super) fn overlay_area(&self) -> Rect {
        let (w, h) = self.visible_size();
        let x = if self.tools.pinned("left") { 68. } else { EDGE };
        let y = if self.tools.pinned("top") { 64. } else { TOP };
        Rect { x, y, w: (w - self.hud_right() - x).max(1.), h: (h - self.hud_bottom() - 52. - y).max(1.) }
    }

    pub(super) fn floating_tools(&self) -> Option<Rect> {
        self.tools.at.map(|_| {
            let bounds = self.tools.bounds.get();
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (x, y) = self.tool_position(w, h);
            Rect { x, y, w, h }
        })
    }

    pub(super) fn place_overlay(&self, area: Rect, spot: Rect) -> Rect {
        let panels = [self.map_bounds(), self.floating_tools(), self.group_cover()];
        let fits = |r: &Rect| {
            r.x >= area.x
                && r.y >= area.y
                && r.x + r.w <= area.x + area.w
                && r.y + r.h <= area.y + area.h
                && panels.iter().flatten().all(|other| !r.overlaps(*other))
        };
        if fits(&spot) {
            return spot;
        }
        let distance = |r: &Rect| (r.x - spot.x).hypot(r.y - spot.y);
        panels
            .iter()
            .flatten()
            .flat_map(|other| {
                [
                    Rect { x: other.x - 12. - spot.w, ..spot },
                    Rect { x: other.x + other.w + 12., ..spot },
                    Rect { y: other.y - 12. - spot.h, ..spot },
                    Rect { y: other.y + other.h + 12., ..spot },
                ]
            })
            .filter(fits)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .unwrap_or(spot)
    }

    pub(super) fn toggle_map(&mut self, cx: &mut Context<Self>) {
        self.tools.map_drag = None;
        self.tools.minimap = !self.tools.minimap;
        self.tools.save();
        cx.notify();
    }

    fn toolbar_area(&self) -> XY {
        ((self.size.0 - self.inspector_width()).max(120.), self.size.1.max(120.))
    }

    fn tool_position(&self, w: f32, h: f32) -> XY {
        let (width, height) = self.toolbar_area();
        let (mut x, mut y) = self.tools.at.unwrap_or(((width - w) / 2., (height - h) / 2.));
        if self.tools.at.is_none() {
            match self.tools.dock {
                "top" => y = TOP,
                "bottom" => y = height - h - EDGE,
                "right" => x = width - w - EDGE,
                _ => x = EDGE,
            }
        }
        (between(x, EDGE, width - w - EDGE), between(y, TOP, height - h - EDGE))
    }

    pub(super) fn flyout_rect(&self, panel: Panel) -> Rect {
        let (width, height) = self.toolbar_area();
        let max_width = match panel {
            Panel::Group => 240.,
            Panel::Help if self.read_only => 640.,
            Panel::Help => 940.,
            _ => 320.,
        };
        let w = (width - EDGE * 2.).clamp(120., max_width);
        let h = (height - EDGE - TOP).clamp(
            100.,
            match panel {
                Panel::Dock => 208.,
                Panel::Help => 660.,
                Panel::Group if self.read_only => 140.,
                Panel::Group => 324.,
                _ => 520.,
            },
        );
        if panel == Panel::Nodes && self.manage.list.quick {
            return Rect { x: (width - w) / 2., y: TOP, w, h };
        }
        if let Some((x, y)) = self.anchor {
            return Rect { x, y, w, h };
        }
        let bounds = self.tools.bounds.get();
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (bx, by) = self.tool_position(bw, bh);
        let (ax, ay) = self.tools.anchor(panel).map(|b| self.local(b.get().center())).unwrap_or((bx + bw / 2., by + bh / 2.));
        if self.tools.vertical() {
            let before = bx - GAP - EDGE;
            let after = width - bx - bw - GAP - EDGE;
            let right = if self.tools.dock == "left" { after >= before.min(w) } else { before < after.min(w) };
            let w = w.min(if right { after } else { before }).max(200.).min(width - EDGE * 2.);
            let x = if right { bx + bw + GAP } else { bx - GAP - w };
            Rect { x: between(x, EDGE, width - w - EDGE), y: between(ay - h / 2., TOP, height - h - EDGE), w, h }
        } else {
            let before = by - GAP - TOP;
            let after = height - by - bh - GAP - EDGE;
            let below = if self.tools.dock == "top" { after >= before.min(h) } else { before < after.min(h) };
            let h = h.min(if below { after } else { before }).max(100.);
            let y = if below { by + bh + GAP } else { by - GAP - h };
            Rect { x: between(ax - w / 2., EDGE, width - w - EDGE), y: between(y, TOP, height - h - EDGE), w, h }
        }
    }

    pub(super) fn dock_tools(&mut self, dock: &'static str, cx: &mut Context<Self>) {
        self.tools.dock = dock;
        self.tools.at = None;
        self.tools.save();
        self.panel = None;
        cx.notify();
    }

    pub(super) fn move_tools(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.tools.map_drag.is_some() {
            self.navigate_map(event.position, cx);
            return;
        }
        let Some((start, origin)) = self.tools.drag else { return };
        let (x, y) = self.local(event.position);
        if self.tools.at.is_none() && (x - start.0).hypot(y - start.1) < 3. {
            return;
        }
        self.tools.at = Some((origin.0 + x - start.0, origin.1 + y - start.1));
        let size = self.tools.bounds.get().size;
        self.tools.at = Some(self.tool_position(size.width.into(), size.height.into()));
        cx.notify();
    }

    pub(super) fn release_tools(&mut self, cx: &mut Context<Self>) {
        if self.tools.map_drag.take().is_some() {
            cx.notify();
        }
        if self.tools.drag.take().is_some() {
            self.tools.save();
            cx.notify();
        }
    }

    pub(super) fn toolbar(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let vertical = self.tools.vertical();
        let mut items = vec![
            tool("board-select", "cursor", "canvas.header.select", !self.hand && !self.commenting(), p)
                .on_click(cx.listener(|this, _, _, cx| this.choose_pointer(false, cx))),
            tool("board-hand", "hand", "canvas.header.hand", self.hand, p)
                .on_click(cx.listener(|this, _, _, cx| this.choose_pointer(true, cx))),
        ];
        for (panel, id, glyph, label) in [
            (Panel::Add, "board-add", "plus", "canvas.menu.newNode"),
            (Panel::Library, "board-files", "nav-library", "nav.library"),
            (Panel::Templates, "board-templates", "cube", "canvas.templates.title"),
            (Panel::Nodes, "board-nodes", "view-list", "canvas.header.list"),
            (Panel::Groups, "board-groups", "layers", "canvas.header.groups"),
        ] {
            if (panel == Panel::Templates && !self.realtime())
                || (self.read_only && !matches!(panel, Panel::Nodes | Panel::Groups))
                || (!self.owner() && matches!(panel, Panel::Library | Panel::Templates))
            {
                continue;
            }
            let active = if panel == Panel::Groups { self.group_panel_rect().is_some() } else { self.panel == Some(panel) };
            items.push(
                tool(id, glyph, label, active, p)
                    .relative()
                    .children(self.tools.anchor(panel).map(BoundsCell::track))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_panel(panel, window, cx))),
            );
        }
        if !self.read_only && self.realtime() {
            items.push(
                tool("board-create-frame", "frame", "canvas.menu.newFrame", false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.create_frame(None, cx))),
            );
        }
        if !self.read_only {
            items.push(
                tool("board-group-selected", "group", "canvas.header.group", false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.group(false, cx))),
            );
            items.push(
                tool("board-tidy", "tidy", "canvas.header.tidy", false, p)
                    .when(!self.auto, |b| b.on_click(cx.listener(|this, _, _, cx| this.tidy(cx))))
                    .when(self.auto, |b| b.opacity(0.45).cursor_default()),
            );
        }
        if !self.read_only && self.realtime() {
            items.push(
                tool("board-comment", "chat-plus", "canvas.comments.add", self.commenting(), p)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_comments(cx))),
            );
        }
        if self.owner() {
            items.push(
                tool("tools-cut", "agent-editing", "canvas.cut.title", self.cut.open(), p)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(false, window, cx))),
            );
        }
        items.push(tool("board-fit-tree", "zoom-focus", "canvas.hud.fitTree", false, p).on_click(cx.listener(|this, _, _, cx| {
            this.fit_tree();
            this.viewport_changed(cx);
        })));
        items.push(
            tool("board-sound", if self.tools.sound { "sound" } else { "sound-off" }, "canvas.toolbar.sound", self.tools.sound, p)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_canvas_sound(cx))),
        );
        items.push(
            tool("board-help", "keyboard", "canvas.shortcuts.title", self.panel == Some(Panel::Help), p)
                .relative()
                .children(self.tools.anchor(Panel::Help).map(BoundsCell::track))
                .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Help, window, cx))),
        );
        let (width, height) = self.toolbar_area();
        let length = (items.len() as f32 * 37. + 66.).min(if vertical { height - 84. } else { width - EDGE * 2. });
        let (w, h) = if vertical { (CROSS, length) } else { (length, CROSS) };
        let (x, y) = self.tool_position(w, h);
        let grip = div()
            .id("toolbar-drag")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .when(vertical, |el| el.w_full().h(px(18.)))
            .when(!vertical, |el| el.h_full().w(px(18.)))
            .cursor(if self.tools.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .child(icon("grip", 14, p.tertiary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.tools.drag = Some((this.local(event.position), (x, y)));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let dock = tool("board-dock", &format!("dock-{}", self.tools.dock), "canvas.toolbar.position", self.panel == Some(Panel::Dock), p)
            .relative()
            .children(self.tools.anchor(Panel::Dock).map(BoundsCell::track))
            .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Dock, window, cx)));
        div()
            .id("board-tools")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .p(px(5.))
            .gap(px(2.))
            .when(vertical, |b| b.v_flex())
            .when(!vertical, |b| b.h_flex())
            .rounded(px(16.))
            .occlude()
            .bg(p.surface)
            .shadow(p.popover())
            .child(self.tools.bounds.track())
            .child(grip)
            .child(
                div()
                    .id("board-items")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap(px(3.))
                    .when(vertical, |el| el.v_flex().overflow_y_scroll())
                    .when(!vertical, |el| el.h_flex().overflow_x_scroll())
                    .children(items),
            )
            .child(dock)
            .into_any_element()
    }
}
