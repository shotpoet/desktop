//! 多选对齐和水平等距，按打开菜单时可移动的节点排版

use super::*;
use crate::ui::{
    menu,
    popup::{Align, Place, Side},
};

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Left,
    Top,
    Middle,
    Distribute,
}

const ITEMS: [(Layout, &str); 4] = [
    (Layout::Left, "canvas.menu.alignLeft"),
    (Layout::Top, "canvas.menu.alignTop"),
    (Layout::Middle, "canvas.menu.alignMiddle"),
    (Layout::Distribute, "canvas.menu.distribute"),
];

#[derive(PartialEq)]
pub(in crate::canvas::toolbar) struct Target {
    key: String,
    frame: String,
    x: f64,
    y: f64,
    height: f64,
}

impl Layout {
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
    pub(super) fn alignment_targets(&self) -> Vec<Target> {
        self.selected
            .iter()
            .filter_map(|id| {
                let node = self.node(id)?;
                let rect = self.boxes.get(id)?;
                (!self.pinned(node)).then(|| Target {
                    key: id.clone(),
                    frame: node["frame"].as_str().unwrap_or_default().to_owned(),
                    x: node["x"].as_f64().unwrap_or(rect.x as f64),
                    y: node["y"].as_f64().unwrap_or(rect.y as f64),
                    height: rect.h as f64,
                })
            })
            .collect()
    }

    fn align_nodes(&mut self, how: Layout, before: &[Target], cx: &mut Context<Self>) {
        self.panel = None;
        self.anchor = None;
        cx.notify();
        if self.auto || self.read_only || self.busy || self.closing || self.drag.is_some() {
            return;
        }
        let targets = self.alignment_targets();
        if targets != before {
            return toast::error(cx, t("canvas.history.changed"));
        }
        let Some(changes) = how.positions(self, targets).and_then(|positions| self.placement_changes(positions)) else { return };
        self.flush_inspector(cx);
        self.change(changes, cx);
    }

    pub(in crate::canvas) fn alignment_rows(&self, p: Palette, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let Some(before) = &self.tools.alignment_context else { return Vec::new() };
        ITEMS
            .into_iter()
            .map(|(how, label)| {
                let row = panels::row(label, "more-lines", t(label), p);
                if !self.busy && how.enough(before.len()) {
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
        if self.read_only || self.auto || self.busy || self.closing {
            return;
        }
        let before = Rc::new(self.alignment_targets());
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
