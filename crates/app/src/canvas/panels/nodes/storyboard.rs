//! 素材视图与节点列表共享排序和状态筛选，各媒体栏独立滚动

use super::*;
use crate::ui::{
    menu::{self, MenuView},
    popup::{Align, BoundsCell, Place, Side},
};

const GAP: f32 = 12.;
const MIN_COLUMN: f32 = 240.;
const MIN_CARD: f32 = 160.;

#[derive(Default)]
pub(super) struct Board {
    targets: [BoundsCell; 2],
    menu: Option<(usize, Entity<MenuView>, Subscription)>,
    grid: [UniformListScrollHandle; 2],
    list: [ScrollHandle; 2],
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
        self.panel == Some(Panel::Nodes) && !self.manage.list.quick && self.manage.list.board.is_some()
    }

    pub(in crate::canvas::panels) fn open_storyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Nodes) || self.manage.list.quick || self.denied {
            return;
        }
        self.playback.clear(cx);
        self.manage.list.board = Some(Board::default());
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
            .h(px(52.))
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
            this.close_storyboard();
            this.focus.focus(window, cx);
            cx.notify();
        })))
    }

    pub(in crate::canvas) fn storyboard(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = &self.manage.list.board else { return div().into_any_element() };
        let p = cx.theme();
        // 音频栏是否出现取决于显示范围，不随状态筛选变化
        let audio = self.nodes.iter().any(|n| self.boxes.contains_key(key(n)) && category(n) == 3);
        let columns = if audio { [4, 1, 2, 3].as_slice() } else { [4, 1, 2].as_slice() };
        let width = (self.size.0 / columns.len() as f32).max(MIN_COLUMN);
        let mut items: [Vec<Card>; 5] = Default::default();
        for Entry { node, label, state } in self.matches(cx) {
            let label = if matches!(state, 1 | 2) { t(STATES[state]) } else { label };
            items[category(node)].push(Card { id: key(node).to_owned(), state, label });
        }
        let header = self.storyboard_header(board, window, cx);
        let mut body = div().id("storyboard-columns").h_flex().flex_1().min_h_0().overflow_x_scroll();
        for &kind in columns {
            let cards = std::mem::take(&mut items[kind]);
            let column = div()
                .w(px(width))
                .flex_none()
                .h_full()
                .v_flex()
                .min_h_0()
                .when(kind != 4, |el| el.border_l_1().border_color(p.border))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(40.))
                        .px(px(16.))
                        .flex_none()
                        .t_body()
                        .text_color(p.secondary)
                        .child(t(KINDS[kind]))
                        .child(div().tabular().text_color(p.tertiary).child(cards.len().to_string())),
                );
            let content = if cards.is_empty() {
                div().px(px(16.)).t_caption().text_color(p.tertiary).child(t("canvas.find.empty")).into_any_element()
            } else if matches!(kind, 1 | 2) {
                self.storyboard_grid(kind, width - 33., cards, &board.grid[kind - 1], cx)
            } else {
                div()
                    .id(("storyboard-column", kind))
                    .track_scroll(&board.list[kind - 3])
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(GAP))
                    .px(px(16.))
                    .pb(px(16.))
                    .children(cards.iter().filter_map(|card| self.storyboard_card(card, kind, None, cx)))
                    .into_any_element()
            };
            body = body.child(column.child(content));
        }
        let measure = self.bounds.clone();
        div()
            .id("canvas-storyboard")
            .absolute()
            .inset_0()
            .v_flex()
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
            .child(header)
            .child(body)
            .with_animation("storyboard-enter", Animation::new(Duration::from_millis(150)).with_easing(ui::motion::ease_out), |el, t| {
                el.opacity(t)
            })
            .into_any_element()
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
                this.load_matching_poster(|_, node| keys.contains(key(node)), cx);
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
                if this.storyboard_active() && this.node(&id).is_some_and(|node| category(node) == kind) {
                    this.choose_match(Some(&id), window, cx);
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
        if kind == 4 {
            let content = layout::prompt(node);
            let text = content.trim();
            let body = text.strip_prefix(title).and_then(|s| s.strip_prefix('\n')).unwrap_or(text).trim();
            if !body.is_empty() {
                button = button.child(div().t_small().text_color(p.secondary).line_clamp(6).child(body.to_owned()));
            }
        }
        Some(button.into_any_element())
    }

    fn storyboard_face(&self, node: &Value, prompt: &str, size: f32, cx: &App) -> Div {
        let p = cx.theme();
        let draft = node["kind"] == "draft";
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
