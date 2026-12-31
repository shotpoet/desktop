//! 多选对齐和水平等距，按打开菜单时可移动的节点排版

use super::*;
use crate::ui::{
    menu,
    popup::{Align, Place, Side},
};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::canvas) enum Alignment {
    Left,
    Top,
    Middle,
    Distribute,
}

const ITEMS: [(Alignment, &str); 4] = [
    (Alignment::Left, "canvas.menu.alignLeft"),
    (Alignment::Top, "canvas.menu.alignTop"),
    (Alignment::Middle, "canvas.menu.alignMiddle"),
    (Alignment::Distribute, "canvas.menu.distribute"),
];

#[derive(PartialEq)]
pub(in crate::canvas::toolbar) struct Target {
    key: String,
    frame: String,
    x: f64,
    y: f64,
    height: f64,
}

impl Alignment {
    fn enough(self, count: usize) -> bool {
        count >= if self == Self::Distribute { 3 } else { 2 }
    }

    fn positions(self, canvas: &Canvas, mut items: Vec<Target>) -> Option<Vec<(&Value, f64, f64)>> {
        if !self.enough(items.len()) {
            return None;
        }
        items.sort_by(|a, b| a.x.total_cmp(&b.x));
        let last = items.len() - 1;
        let left = items[0].x;
        let step = (items[last].x - left) / last as f64;
        let top = items.iter().map(|item| item.y).reduce(f64::min)?;
        let middle = (top + items.iter().map(|item| item.y + item.height).reduce(f64::max)?) / 2.;
        let mut targets = Vec::with_capacity(items.len());
        for (index, item) in items.into_iter().enumerate() {
            // 未调整的轴和等距排列的两端沿用原始精度
            let round = |current: f64, aligned: f64| if current == aligned { current } else { (aligned + 0.5).floor() };
            let (x, y) = match self {
                Self::Left => (left, item.y),
                Self::Top => (item.x, top),
                Self::Middle => (item.x, round(item.y, middle - item.height / 2.)),
                Self::Distribute if index == 0 || index == last => (item.x, item.y),
                Self::Distribute => (round(item.x, left + step * index as f64), item.y),
            };
            targets.push((canvas.node(&item.key)?, x, y));
        }
        Some(targets)
    }
}

pub(in crate::canvas::toolbar) struct AlignmentMenu {
    view: Entity<menu::MenuView>,
    anchor: Bounds<Pixels>,
    _events: Subscription,
}

impl Canvas {
    /// 位置与归属以排队中的落点为准
    pub(super) fn alignment_targets(&self, ids: &[String]) -> Vec<Target> {
        ids.iter()
            .filter_map(|id| {
                let node = self.node(id)?;
                let rect = self.boxes.get(id)?;
                let place = self.pending_move(id).unwrap_or(node);
                let point = manage::frames::point_of(place);
                (!self.pinned(node)).then(|| Target {
                    key: id.clone(),
                    frame: manage::frames::frame_of(place).to_owned(),
                    x: point["x"].as_f64().unwrap_or(rect.x as f64),
                    y: point["y"].as_f64().unwrap_or(rect.y as f64),
                    height: rect.h as f64,
                })
            })
            .collect()
    }

    pub(in crate::canvas) fn aligned(&self, how: Alignment, ids: &[String]) -> Option<Value> {
        self.placement_changes(how.positions(self, self.alignment_targets(ids))?)
    }

    fn align_nodes(&mut self, how: Alignment, before: &[Target], cx: &mut Context<Self>) {
        self.panel = None;
        self.anchor = None;
        cx.notify();
        if self.auto || self.read_only || self.closing || self.drag.is_some() {
            return;
        }
        if self.alignment_targets(&self.selected) != before {
            return toast::error(cx, t("canvas.history.changed"));
        }
        self.arrange(edit::Arrange::Align(how, before.iter().map(|target| target.key.clone()).collect()), cx);
    }

    pub(in crate::canvas) fn alignment_rows(&self, p: Palette, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let Some(before) = &self.tools.alignment_context else { return Vec::new() };
        ITEMS
            .into_iter()
            .map(|(how, label)| {
                let row = panels::row(label, "more-lines", t(label), p);
                if how.enough(before.len()) {
                    let before = before.clone();
                    row.on_click(cx.listener(move |this, _, _, cx| this.align_nodes(how, &before, cx)))
                } else {
                    row.opacity(0.4).cursor_default()
                }
            })
            .collect()
    }

    pub(super) fn movable_count(&self) -> usize {
        self.selected
            .iter()
            .filter_map(|id| self.node(id))
            .filter(|node| self.boxes.contains_key(key(node)) && !self.pinned(node))
            .take(3)
            .count()
    }

    fn dismiss_align(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tools.aligning = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn open_align(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.auto || self.closing {
            return;
        }
        let before = Rc::new(self.alignment_targets(&self.selected));
        if before.len() < 2 {
            return;
        }
        let epoch = self.access_epoch;
        let entries = ITEMS
            .into_iter()
            .map(|(how, label)| {
                let target = cx.weak_entity();
                let enabled = how.enough(before.len());
                let before = before.clone();
                let mut item = menu::Item::new(t(label), move |_, cx| {
                    let _ = target.update(cx, |this, cx| {
                        if this.access_epoch == epoch && this.tools.aligning.is_some() {
                            this.align_nodes(how, &before, cx);
                        }
                    });
                });
                item.disabled = !enabled;
                menu::Entry::Item(item)
            })
            .collect();
        let view = cx.new(|_| menu::MenuView::new(entries, 228.));
        let events = cx.subscribe_in(&view, window, |this, _, _, window, cx| this.dismiss_align(window, cx));
        self.tools.aligning = Some(AlignmentMenu { view, anchor: bounds, _events: events });
        cx.notify();
    }

    pub(super) fn align_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.tools.aligning.as_ref()?;
        let target = cx.weak_entity();
        Some(menu::show(window, cx, &menu.view, menu.anchor, Place::new(Side::Below, Align::Start, 6.).menu(), move |window, cx| {
            let _ = target.update(cx, |this, cx| this.dismiss_align(window, cx));
        }))
    }
}
