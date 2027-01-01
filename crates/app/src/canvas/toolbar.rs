//! 工具栏停靠、拖动与面板定位，位置只保存在本机

use super::*;
use crate::ui::popup::BoundsCell;
pub(super) mod arrange;
pub(super) mod node;
mod picked;
mod selection;
mod tidied;

pub(super) use selection::Alignment;
pub(super) use tidied::Tidied;

/// 工具栏与画布区边缘的距离
pub(super) const EDGE: f32 = 8.;
const GAP: f32 = 8.;
/// 工具栏的宽度，带名称时加宽
pub(super) const CROSS: f32 = 48.;
const LABELED: f32 = 60.;

pub(super) struct Toolbar {
    pub(super) minimap: bool,
    /// 显示全部连线，否则只显示与选中节点相关的连线
    pub(super) wires: bool,
    /// 拖动节点时对齐网格
    pub(super) snap: bool,
    /// 在图标下方显示名称
    pub(super) labels: bool,
    /// 添加节点后面板保持打开
    pub(super) keep_adding: bool,
    pub(super) sound: bool,
    /// 替换为现有图片后接着打开高清的节点
    pub(super) upscale_next: Option<String>,
    pub(super) framing: Option<surface::Framing>,
    /// 选中节点时新建的图片与视频自动接入该节点
    pub(super) auto_wire: bool,
    /// 生成完成后移到结果所在位置
    pub(super) locate: bool,
    /// 生成器显示影视指导
    pub(super) guide: bool,
    /// 影视指导各类最近使用的内容与时间
    pub(super) recent_guides: HashMap<String, Vec<(String, i64)>>,
    pub(super) enter_sends: bool,
    pub(super) enter_held: bool,
    pub(super) map_drag: Option<minimap::Projection>,
    pub(super) node_tools: HashMap<&'static str, arrange::Order>,
    arranging: Option<arrange::Dialog>,
    aligning: Option<selection::AlignmentMenu>,
    alignment_context: Option<Rc<Vec<selection::Target>>>,
    pub(super) dock: &'static str,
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
        let anchors = [Panel::Add, Panel::Nodes, Panel::Library, Panel::Tools].into_iter().map(|p| (p, BoundsCell::default())).collect();
        Self {
            dock,
            at,
            anchors,
            drag: None,
            bounds: BoundsCell::default(),
            minimap: state["minimap"] != false,
            wires: state["wires"] != false,
            snap: state["snap"] != false,
            labels: state["labels"] == true,
            keep_adding: state["keepAdding"] == true,
            sound: state["sound"] != false,
            upscale_next: None,
            framing: None,
            auto_wire: state["autoWire"] != false,
            locate: state["locate"] == true,
            guide: state["guide"] != false,
            recent_guides: serde_json::from_value(state["recentGuides"].clone()).unwrap_or_default(),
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
            "enterSends":self.enter_sends, "nodeTools":self.node_tools, "wires":self.wires, "snap":self.snap,
            "labels":self.labels, "keepAdding":self.keep_adding, "autoWire":self.auto_wire, "locate":self.locate, "guide":self.guide,
            "recentGuides":self.recent_guides,
        });
        let _ = std::fs::write(file, state.to_string());
    }

    /// 工具栏较窄一边的长度
    pub(super) fn cross(&self) -> f32 {
        if self.labels { LABELED } else { CROSS }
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

pub(super) fn between(n: f32, min: f32, max: f32) -> f32 {
    n.min(max).max(min).round()
}

impl Canvas {
    /// 双击放大到可见区域中央
    pub(super) fn focus_card(&mut self, rect: Rect, cx: &mut Context<Self>) {
        self.glide_to(self.frame_camera(rect, 2.), cx);
    }

    /// 浮层避开停靠工具栏、属性面板和底部缩放按钮
    pub(super) fn overlay_area(&self) -> Rect {
        let (w, h) = self.visible_size();
        let side = self.tools.cross() + EDGE * 2.;
        let pad = |dock: &str| if self.tools.pinned(dock) { side } else { 16. };
        let (x, y) = (pad("left"), pad("top").max(if self.chat_open { 16. } else { 52. }));
        Rect { x, y, w: (w - pad("right") - x).max(1.), h: (h - self.dock_bottom() - frame::DOCK_HEIGHT - 12. - y).max(1.) }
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
                "top" => y = EDGE,
                "bottom" => y = height - h - EDGE,
                "right" => x = width - w - EDGE,
                _ => (x, y) = (EDGE, EDGE),
            }
        }
        (between(x, EDGE, width - w - EDGE), between(y, EDGE, height - h - EDGE))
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
        let h = (height - EDGE * 2.).clamp(
            100.,
            match panel {
                Panel::Dock => 300.,
                Panel::Add => 416.,
                Panel::Tools => 560.,
                Panel::Help => 660.,
                Panel::Group if self.read_only => 140.,
                Panel::Group => 324.,
                _ => 520.,
            },
        );
        if panel == Panel::Nodes && self.manage.list.quick {
            return Rect { x: (width - w) / 2., y: EDGE, w, h };
        }
        let branch = self.branch.filter(|_| panel == Panel::Add).map(|branch| branch.at);
        if let Some((x, y)) = self.anchor.or(branch) {
            return Rect { x, y, w, h };
        }
        let bounds = self.tools.bounds.get();
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (bx, by) = self.tool_position(bw, bh);
        let anchor = self.tools.anchor(if panel == Panel::Dock { Panel::Tools } else { panel }).map(BoundsCell::get);
        let (ax, ay) = anchor.map_or((bx + bw / 2., by), |b| (self.local(b.center()).0, self.local(b.origin).1));
        if self.tools.vertical() {
            let before = bx - GAP - EDGE;
            let after = width - bx - bw - GAP - EDGE;
            let right = if self.tools.dock == "left" { after >= before.min(w) } else { before < after.min(w) };
            let w = w.min(if right { after } else { before }).max(200.).min(width - EDGE * 2.);
            let x = if right { bx + bw + GAP } else { bx - GAP - w };
            Rect { x: between(x, EDGE, width - w - EDGE), y: between(ay, EDGE, height - h - EDGE), w, h }
        } else {
            let before = by - GAP - EDGE;
            let after = height - by - bh - GAP - EDGE;
            let below = if self.tools.dock == "top" { after >= before.min(h) } else { before < after.min(h) };
            let h = h.min(if below { after } else { before }).max(100.);
            let y = if below { by + bh + GAP } else { by - GAP - h };
            Rect { x: between(ax - w / 2., EDGE, width - w - EDGE), y: between(y, EDGE, height - h - EDGE), w, h }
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

    /// 工具栏下缘在画布区内的位置
    pub(super) fn toolbar_bottom(&self) -> f32 {
        let bounds = self.tools.bounds.get();
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        self.tool_position(w, h).1 + h
    }

    fn tool_item(
        &self,
        (id, glyph, label): (&'static str, &'static str, &str),
        active: bool,
        p: Palette,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let labels = self.tools.labels;

        div()
            .id(id)
            .relative()
            .flex_none()
            .v_flex()
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .map(|item| if labels { item.w(px(48.)).h(px(54.)).pt(px(6.)).gap(px(4.)) } else { item.size(px(36.)).justify_center() })
            .when(active, |item| item.bg(p.surface_hover))
            .hover(|item| item.bg(p.surface_hover))
            .active(|item| item.bg(p.surface_pressed))
            .child(icon(glyph, 22, if active { p.primary } else { p.secondary }))
            .when(labels, |item| {
                item.child(
                    div()
                        .text_size(px(10.))
                        .line_height(px(16.))
                        .max_w_full()
                        .truncate()
                        .text_color(if active { p.primary } else { p.tertiary })
                        .child(t(label)),
                )
            })
            .when(!labels && !active, |item| item.tooltip(ui::tooltip::text(t(label))))
            .on_click(on_click)
    }

    /// 悬浮工具栏：节点列表与资产库、添加节点与全部功能，分隔线可拖动工具栏
    pub(super) fn toolbar(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let vertical = self.tools.vertical();
        let labels = self.tools.labels;
        let item = |panel: Panel, id: &'static str, glyph: &'static str, label: &'static str| {
            self.tool_item(
                (id, glyph, label),
                self.panel == Some(panel),
                p,
                cx.listener(move |this, _, window, cx| this.open_panel(panel, window, cx)),
            )
            .children(self.tools.anchor(panel).map(BoundsCell::track))
        };
        let mut browse = vec![item(Panel::Nodes, "board-nodes", "layers", "canvas.header.list")];
        if self.owner() {
            browse.push(item(Panel::Library, "board-files", "cube", "desktop.nav.assets"));
        }
        let mut build = vec![];
        if !self.read_only {
            build.push(item(Panel::Add, "board-add", "branch-add", "desktop.canvas.add"));
        }
        build.push(item(Panel::Tools, "board-all", "crafts", "desktop.canvas.tools"));
        let (wide, long) = if labels { (48., 54.) } else { (36., 36.) };
        let across = self.tools.cross();
        let rule = if labels { 25. } else { 17. };
        let extent = |count: usize, side: f32| count as f32 * side + count.saturating_sub(1) as f32 * 4.;
        let side = if vertical { long } else { wide };
        let length = 12. + extent(browse.len(), side) + rule + extent(build.len(), side) + if labels { 0. } else { 2. };
        let (w, h) = if vertical { (across, length) } else { (length, if labels { 66. } else { CROSS }) };
        let (x, y) = self.tool_position(w, h);
        let grip = div()
            .id("toolbar-drag")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .map(|el| if vertical { el.w_full().h(px(rule)) } else { el.h_full().w(px(rule)) })
            .cursor(if self.tools.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .child(div().bg(p.alpha2).map(|el| if vertical { el.w(px(24.)).h(px(1.)) } else { el.h(px(24.)).w(px(1.)) }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.tools.drag = Some((this.local(event.position), (x, y)));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let stack = |items: Vec<Stateful<Div>>| {
            div().flex_none().items_center().gap(px(4.)).map(|el| if vertical { el.v_flex() } else { el.h_flex() }).children(items)
        };

        div()
            .id("board-tools")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .p(px(5.))
            .items_center()
            .map(|el| if vertical { el.v_flex() } else { el.h_flex() })
            .rounded(px(16.))
            .border_1()
            .border_color(p.border)
            .occlude()
            .bg(p.surface)
            .shadow(p.tools())
            .child(self.tools.bounds.track())
            .child(stack(browse))
            .child(grip)
            .child(stack(build))
            .into_any_element()
    }
}
