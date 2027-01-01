//! 素材视图与节点列表共享排序和状态筛选。各类素材分区显示，选中的素材就地预览和编辑

mod preview;
mod zones;

use super::*;
use crate::ui::{
    menu::{self, MenuView},
    popup::{Align, BoundsCell, Place, Side},
};

use preview::classes;
use zones::{Slot, Zone, Zones};

const TITLE: f32 = 52.;
const GAP: f32 = 12.;
const MIN_CARD: f32 = 160.;

enum Grab {
    Column { index: usize, x: f32, zones: Zones, places: Vec<Slot> },
    Zone { column: usize, row: usize, y: f32, zones: Zones, places: Vec<Slot> },
    Move { kind: usize, start: XY, at: Option<XY> },
    Preview,
}

pub(super) struct Board {
    zones: Zones,
    grab: Option<Grab>,
    scroll: ScrollHandle,
    /// 图片与视频分区当前的分类，空值为全部
    tabs: [&'static str; 2],
    targets: [BoundsCell; 2],
    menu: Option<(usize, Entity<MenuView>, Subscription)>,
    grid: [UniformListScrollHandle; 2],
    list: [ScrollHandle; 2],
}

impl Board {
    fn new() -> Self {
        Self {
            zones: Zones::load(),
            grab: None,
            scroll: Default::default(),
            tabs: [""; 2],
            targets: Default::default(),
            menu: None,
            grid: Default::default(),
            list: Default::default(),
        }
    }
}

fn chip(id: SharedString, label: String, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(8.))
        .cursor_pointer()
        .t_caption()
        .text_color(if active { p.accent } else { p.secondary })
        .when(active, |d| d.bg(p.alpha2))
        .hover(|d| d.bg(p.surface_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label)
}

struct Card {
    id: String,
    label: String,
    state: usize,
}

fn grid(width: f32) -> (usize, f32) {
    let count = ((width + GAP) / (MIN_CARD + GAP)).floor().max(1.) as usize;
    (count, (width - (count - 1) as f32 * GAP) / count as f32)
}

fn duration(node: &Value) -> Option<String> {
    let seconds = layout::output_seconds(output(node)).or_else(|| node["cut"]["seconds"].as_f64()).filter(|s| *s > 0.)?.round() as u64;
    Some(format!("{:02}:{:02}", seconds / 60, seconds % 60))
}

impl Canvas {
    pub(in crate::canvas) fn storyboard_active(&self) -> bool {
        self.manage.list.board.is_some()
    }

    pub(in crate::canvas::panels) fn open_storyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Nodes) || self.manage.list.quick || self.denied {
            return;
        }
        self.playback.clear(cx);
        self.manage.list.board = Some(Board::new());
        self.panel = None;
        self.anchor = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::canvas) fn close_storyboard(&mut self) {
        self.manage.list.board = None;
    }

    fn board_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.storyboard_active() {
            return;
        }
        let list = &self.manage.list;
        let (names, selected) =
            if index == 0 { (STATES.as_slice(), list.status) } else { (SORT.as_slice(), if list.sort == 2 { 0 } else { list.sort }) };
        let entries = names
            .iter()
            .enumerate()
            .filter(|(i, _)| index == 0 || *i != 2)
            .map(|(i, key)| {
                let target = cx.weak_entity();
                menu::Entry::Item(
                    menu::Item::new(t(key), move |_, cx| {
                        let _ = target.update(cx, |this, cx| {
                            if !this.storyboard_active() {
                                return;
                            }
                            let list = &mut this.manage.list;
                            if index == 0 {
                                list.status = i;
                            } else {
                                list.sort = i;
                            }
                            list.scroll.set_offset(point(px(0.), px(0.)));
                            if let Some(board) = &mut list.board {
                                board.grid = Default::default();
                                board.list = Default::default();
                            }
                            cx.notify();
                        });
                    })
                    .checked(i == selected),
                )
            })
            .collect();
        let view = cx.new(|_| MenuView::new(entries, 196.));
        let subscription = cx.subscribe_in(&view, window, |this, source, _, window, cx| {
            if this.manage.list.board.as_ref().and_then(|b| b.menu.as_ref()).is_some_and(|(_, view, _)| view == source) {
                this.dismiss_board_menu(window, cx);
            }
        });
        if let Some(board) = &mut self.manage.list.board {
            board.menu = Some((index, view, subscription));
        }
        cx.notify();
    }

    fn dismiss_board_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(board) = &mut self.manage.list.board {
            board.menu = None;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    fn storyboard_header(&self, board: &Board, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = cx.theme();
        let mut header = div()
            .h_flex()
            .flex_none()
            .h(px(TITLE))
            .items_center()
            .gap(px(6.))
            .px(px(16.))
            .border_b_1()
            .border_color(p.border)
            .child(div().min_w_0().flex_1().truncate().t_body_strong().child(t("canvas.board.title")));
        let status = self.manage.list.status;
        let filters = [if status == 0 { "common.status" } else { STATES[status] }, "library.sort.trigger"];
        for (index, label) in filters.into_iter().enumerate() {
            header = header.child(
                div()
                    .id(("storyboard-filter", index))
                    .relative()
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.surface_hover))
                    .t_caption()
                    .text_color(if index == 0 && status != 0 { p.primary } else { p.secondary })
                    .child(t(label))
                    .child(icon("chevron-down", 16, p.tertiary))
                    .child(board.targets[index].track())
                    .on_click(cx.listener(move |this, _, window, cx| this.board_menu(index, window, cx))),
            );
        }
        if let Some((index, view, _)) = &board.menu {
            let target = cx.weak_entity();
            header = header.child(menu::show(
                window,
                cx,
                view,
                board.targets[*index].get(),
                Place::new(Side::Below, Align::End, 4.).menu(),
                move |window, cx| {
                    let _ = target.update(cx, |this, cx| this.dismiss_board_menu(window, cx));
                },
            ));
        }
        header.child(tool("close-storyboard", "close", "canvas.board.close", false, p).on_click(cx.listener(|this, _, window, cx| {
            this.leave_storyboard(window, cx);
        })))
    }

    /// 返回画布，选中的节点移到可见处
    pub(in crate::canvas) fn leave_storyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_storyboard();
        self.playback.clear(cx);
        self.focus.focus(window, cx);
        self.bring_into_view();
        self.viewport_changed(cx);
        cx.notify();
    }

    fn zone_header(&self, place: &Slot, count: usize, tab: Option<&'static str>, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let kind = place.zone.kind;
        let mut tabs = div().id(("storyboard-tabs", kind)).h_flex().flex_1().min_w_0().gap(px(2.)).overflow_x_scroll();
        if place.open && !classes(kind).is_empty() && count > 0 {
            for &(class, label) in std::iter::once(&("", "canvas.list.allKinds")).chain(classes(kind)) {
                let id = SharedString::from(format!("storyboard-tab-{kind}-{class}"));
                tabs = tabs.child(chip(id, t(label), tab.unwrap_or_default() == class, p).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(board) = &mut this.manage.list.board {
                        board.tabs[kind - 1] = class;
                        board.grid[kind - 1] = Default::default();
                        cx.notify();
                    }
                })));
            }
        }
        let fold = if place.zone.folded { ("chevron-right", "canvas.frames.expand") } else { ("chevron-down", "canvas.frames.collapse") };
        div()
            .h_flex()
            .flex_none()
            .h(px(zones::HEADER))
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .pr(px(12.))
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let start = this.board_point(event.position);
                    if let Some(board) = &mut this.manage.list.board {
                        board.grab = Some(Grab::Move { kind, start, at: None });
                        cx.notify();
                    }
                }),
            )
            .child(
                tool(("storyboard-fold", kind), fold.0, fold.1, false, p)
                    .size(px(28.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(board) = &mut this.manage.list.board {
                            board.zones.fold(kind);
                            board.zones.save();
                            cx.notify();
                        }
                    })),
            )
            .child(div().flex_none().t_body().text_color(p.secondary).child(t(KINDS[kind])))
            .child(div().flex_none().t_body().tabular().text_color(p.tertiary).child(count.to_string()))
            .child(div().w(px(4.)).flex_none())
            .child(tabs)
    }

    /// 鼠标在素材区内容里的位置
    fn board_point(&self, position: Point<Pixels>) -> XY {
        let (x, y) = self.local(position);
        let scrolled = self.manage.list.board.as_ref().map_or(0., |board| f32::from(board.scroll.offset().x));
        (x - scrolled, y - TITLE)
    }

    fn board_places(&self, board: &Board, counts: &[usize; 5]) -> Vec<Slot> {
        let width = board.zones.width(self.board_widths(&board.zones).0);
        board.zones.places(width, (self.size.1 - TITLE).max(1.), counts)
    }

    fn drag_board(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.manage.list.board.as_ref().is_none_or(|board| board.grab.is_none()) {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            return self.drop_board(cx);
        }
        let (x, y) = self.board_point(event.position);
        let total = (self.size.0 - self.inspector_width()).max(1.);
        let left = self.local(event.position).0;
        let Some(board) = &mut self.manage.list.board else { return };
        match &mut board.grab {
            Some(Grab::Column { index, x: start, zones, places }) => {
                board.zones = zones.clone();
                board.zones.resize_column(*index, places, x - *start);
            }
            Some(Grab::Zone { column, row, y: start, zones, places }) => {
                board.zones = zones.clone();
                board.zones.resize_zone(*column, *row, places, y - *start);
            }
            Some(Grab::Preview) => board.zones.preview = ((total - left) / total).clamp(0.1, 0.9),
            Some(Grab::Move { start, at, .. }) => {
                if at.is_some() || (x - start.0).hypot(y - start.1) > 4. {
                    *at = Some((x, y));
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn drop_board(&mut self, cx: &mut Context<Self>) {
        let Some(grab) = self.manage.list.board.as_mut().and_then(|board| board.grab.take()) else { return };
        if let Grab::Move { kind, at: Some(at), .. } = grab {
            let counts = self.board_counts();
            let places = self.manage.list.board.as_ref().map(|board| self.board_places(board, &counts)).unwrap_or_default();
            if let Some(board) = &mut self.manage.list.board
                && let Some(drop) = Zones::drop_at(&places, at)
            {
                board.zones.relocate(kind, drop);
            }
        }
        if let Some(board) = &self.manage.list.board {
            board.zones.save();
        }
        cx.notify();
    }

    /// 各类素材的数量，不随状态与分类筛选变化
    fn board_counts(&self) -> [usize; 5] {
        let mut counts = [0; 5];
        for node in self.nodes.iter().filter(|node| self.boxes.contains_key(key(node))) {
            counts[category(node)] += 1;
        }
        counts
    }

    pub(in crate::canvas) fn storyboard(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = &self.manage.list.board else { return div().into_any_element() };
        let p = cx.theme();
        let counts = self.board_counts();
        let mut items: [Vec<Card>; 5] = Default::default();
        for Entry { node, label, state } in self.matches(cx) {
            let kind = category(node);
            if matches!(kind, 1 | 2) && !board.tabs[kind - 1].is_empty() && self.class(node) != board.tabs[kind - 1] {
                continue;
            }
            let label = if matches!(state, 1 | 2) { t(STATES[state]) } else { label };
            items[kind].push(Card { id: key(node).to_owned(), state, label });
        }
        let (width, side) = self.board_widths(&board.zones);
        let height = (self.size.1 - TITLE).max(1.);
        let places = self.board_places(board, &counts);
        let moving = match &board.grab {
            Some(Grab::Move { kind, at: Some(at), .. }) => Some((*kind, *at)),
            _ => None,
        };
        let header = self.storyboard_header(board, window, cx);
        let mut body = div().relative().w(px(board.zones.width(width))).h(px(height)).flex_none();
        for place in &places {
            let Zone { kind, .. } = place.zone;
            let Rect { x, y, w, h } = place.rect;
            let cards = std::mem::take(&mut items[kind]);
            let tab = matches!(kind, 1 | 2).then(|| board.tabs[kind - 1]);
            let content = if !place.open {
                None
            } else if cards.is_empty() {
                Some(div().px(px(16.)).t_caption().text_color(p.tertiary).child(t("canvas.find.empty")).into_any_element())
            } else if matches!(kind, 1 | 2) {
                Some(self.storyboard_grid(kind, w - 33., cards, &board.grid[kind - 1], cx))
            } else {
                Some(
                    div()
                        .id(("storyboard-column", kind))
                        .track_scroll(&board.list[kind - 3])
                        .v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(8.))
                        .pb(px(16.))
                        .children(cards.iter().filter_map(|card| self.storyboard_card(card, kind, None, cx)))
                        .into_any_element(),
                )
            };
            body = body.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .v_flex()
                    .overflow_hidden()
                    .when(place.column > 0, |d| d.border_l_1().border_color(p.border))
                    .when(place.row > 0, |d| d.border_t_1().border_color(p.border))
                    .when(moving.is_some_and(|(moved, _)| moved == kind), |d| d.opacity(0.5))
                    .child(self.zone_header(place, counts[kind], tab, cx))
                    .children(content),
            );
        }
        for (column, row) in places.iter().filter(|place| place.open).map(|place| (place.column, place.row)) {
            let Some(place) = places.iter().find(|place| place.column == column && place.row == row) else { continue };
            if !places.iter().any(|next| next.column == column && next.row > row && next.open) {
                continue;
            }
            let Rect { x, y, w, h } = place.rect;
            body = body.child(
                div()
                    .id(SharedString::from(format!("storyboard-row-{column}-{row}")))
                    .absolute()
                    .left(px(x))
                    .top(px(y + h - 4.))
                    .w(px(w))
                    .h(px(8.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .hover(|d| d.bg(p.alpha2))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let y = this.board_point(event.position).1;
                            this.grab_board(|zones, places| Grab::Zone { column, row, y, zones, places }, cx);
                        }),
                    ),
            );
        }
        for place in places.iter().filter(|place| place.row == 0 && place.column > 0) {
            let index = place.column - 1;
            body = body.child(
                div()
                    .id(("storyboard-divider", index))
                    .absolute()
                    .left(px(place.rect.x - 4.))
                    .top_0()
                    .w(px(8.))
                    .h_full()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(|d| d.bg(p.alpha2))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let x = this.board_point(event.position).0;
                            this.grab_board(|zones, places| Grab::Column { index, x, zones, places }, cx);
                        }),
                    ),
            );
        }
        if let Some((kind, at)) = moving {
            let line = Zones::drop_at(&places, at).and_then(|drop| Zones::drop_line(&places, drop, height));
            body = body
                .children(line.map(|r| div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).rounded_full().bg(p.accent)))
                .child(
                    div()
                        .absolute()
                        .left(px(at.0 + 10.))
                        .top(px(at.1 + 10.))
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(10.))
                        .bg(p.surface)
                        .shadow(p.popover())
                        .t_body()
                        .child(t(KINDS[kind])),
                );
        }
        let measure = self.bounds.clone();
        let split = (side > 0.).then(|| {
            div()
                .id("storyboard-preview-divider")
                .absolute()
                .left(px(width - 4.))
                .top(px(TITLE))
                .bottom_0()
                .w(px(8.))
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(|d| d.bg(p.alpha2))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_board(|_, _| Grab::Preview, cx);
                    }),
                )
        });
        div()
            .id("canvas-storyboard")
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.background)
            .child(
                canvas(
                    move |bounds, window, _| {
                        if measure.replace(bounds).size != bounds.size {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.scrub(event, cx);
                this.drag_board(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.end_scrub(event, window, cx);
                    this.drop_board(cx);
                }),
            )
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_board(cx)))
            .child(
                div().absolute().left_0().top_0().bottom_0().w(px(width + side)).v_flex().child(header).child(
                    div()
                        .h_flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("storyboard-zones")
                                .track_scroll(&board.scroll)
                                .w(px(width))
                                .h_full()
                                .flex_none()
                                .overflow_x_scroll()
                                .child(body),
                        )
                        .children(self.board_preview(side, p, cx)),
                ),
            )
            .children(split)
            .with_animation("storyboard-enter", Animation::new(Duration::from_millis(150)).with_easing(ui::motion::ease_out), |el, t| {
                el.opacity(t)
            })
            .into_any_element()
    }

    fn grab_board(&mut self, grab: impl FnOnce(Zones, Vec<Slot>) -> Grab, cx: &mut Context<Self>) {
        let counts = self.board_counts();
        let Some(board) = &self.manage.list.board else { return };
        let grab = grab(board.zones.clone(), self.board_places(board, &counts));
        if let Some(board) = &mut self.manage.list.board {
            board.grab = Some(grab);
            cx.notify();
        }
    }

    fn storyboard_grid(
        &self,
        kind: usize,
        width: f32,
        cards: Vec<Card>,
        scroll: &UniformListScrollHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (count, cell) = grid(width);
        let rows = cards.len().div_ceil(count);
        let render = cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let start = (range.start * count).min(cards.len());
            let end = (range.end * count).min(cards.len());
            let visible = &cards[start..end];
            if kind == 2 {
                let keys = visible.iter().map(|card| card.id.as_str()).collect::<HashSet<_>>();
                this.load_matching_poster(|this, node| keys.contains(key(node)) || this.selected.iter().any(|id| id == key(node)), cx);
            }
            visible
                .chunks(count)
                .map(|row| {
                    div()
                        .w_full()
                        .h_flex()
                        .gap(px(GAP))
                        .pb(px(GAP))
                        .children(row.iter().filter_map(|card| this.storyboard_card(card, kind, Some(cell), cx)))
                })
                .collect::<Vec<_>>()
        });
        div()
            .flex_1()
            .min_h_0()
            .px(px(16.))
            .overflow_hidden()
            .child(uniform_list(("storyboard-grid", kind), rows, render).track_scroll(scroll).size_full())
            .into_any_element()
    }

    fn storyboard_card(&self, card: &Card, kind: usize, width: Option<f32>, cx: &Context<Self>) -> Option<AnyElement> {
        let node = self.node(&card.id)?;
        let id = card.id.clone();
        let p = cx.theme();
        let primary = self.selected.last() == Some(&id);
        let prompt = if matches!(node["kind"].as_str(), Some("draft" | "generation")) { words(node) } else { String::new() };
        let title = edit::custom_title(node).unwrap_or_else(|| if prompt.trim().is_empty() { &card.label } else { prompt.trim() });
        let mut button = div()
            .id(SharedString::from(format!("storyboard-node-{kind}-{id}")))
            .v_flex()
            .flex_none()
            .gap(px(8.))
            .p(px(8.))
            .rounded(px(16.))
            .cursor_pointer()
            .hover(|s| s.bg(p.surface_hover))
            .when(primary, |el| el.bg(p.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.storyboard_active() && this.boxes.contains_key(&id) {
                    this.select(vec![id.clone()], cx);
                    this.focus.focus(window, cx);
                }
            }));
        if let Some(width) = width {
            button = button.w(px(width)).child(self.storyboard_face(node, &prompt, width - 16., cx));
        }
        let title_row = div()
            .w_full()
            .h(px(20.))
            .h_flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .when(width.is_none(), |el| el.child(icon(glyph(node), 16, p.tertiary)))
            .child(div().min_w_0().flex_1().t_body().truncate().text_color(p.primary).child(title.replace('\n', " ")))
            .children(duration(node).map(|time| div().t_caption().tabular().flex_none().text_color(p.tertiary).child(time)))
            .when(card.label != title, |el| {
                el.child(
                    div().t_caption().truncate().text_color(if card.state == 2 { p.warning } else { p.tertiary }).child(card.label.clone()),
                )
            });
        button = button.child(title_row);
        Some(button.into_any_element())
    }

    fn storyboard_face(&self, node: &Value, prompt: &str, size: f32, cx: &App) -> Div {
        let p = cx.theme();
        let draft = node["kind"] == "draft";
        if !draft && preview(node).is_none() && matches!(output(node)["status"].as_str(), Some("pending" | "running" | "queued")) {
            let size = (size, size * 0.75);
            return div().w(px(size.0)).h(px(size.1)).flex_none().child(self.media_face(node, size, p, cx));
        }
        let face = div()
            .w(px(size))
            .h(px(size * 0.75))
            .flex_none()
            .rounded(px(12.))
            .overflow_hidden()
            .when(draft, |el| el.border_1().border_dashed().border_color(p.border))
            .when(!draft, |el| el.bg(p.surface_hover));
        let image = if node["scene"].is_object() {
            self.director_thumbnail(node).map(ImageSource::from)
        } else {
            preview(node)
                .and_then(|path| self.store.read(cx).image(path))
                .map(ImageSource::from)
                .or_else(|| self.video_posters.get(node).map(|poster| ImageSource::from(poster.image.clone())))
        };
        if let Some(image) = image {
            face.child(img(image).object_fit(ObjectFit::Contain).size_full())
        } else if draft && !prompt.is_empty() {
            face.p(px(12.)).child(div().t_small().line_clamp(5).text_color(p.tertiary).child(prompt.to_owned()))
        } else {
            face.flex().items_center().justify_center().child(icon(glyph(node), 24, p.tertiary))
        }
    }
}
