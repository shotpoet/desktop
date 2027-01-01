//! 版本差异与分场提示只参与排版，编辑时隐藏

use crate::ui::wash::Wash as _;
use gpui_kit::component::tooltip::Tooltip;

use super::super::storyboard::duration_label;
use super::*;
use crate::i18n::{t, t_with};
use crate::theme::Typography;

impl Editor {
    pub(in crate::stages::script) fn locate_mark(&mut self, at: Pos, cx: &mut Context<Self>) {
        self.selection_rect.set(None);
        self.model.set_caret(at);
        if at.block >= self.model.doc.blocks.len() {
            self.scroll.scroll_to_bottom();
        } else {
            self.center.set(true);
        }
        cx.notify();
    }

    pub(super) fn deletions(&self, index: usize, p: Palette) -> Option<Div> {
        let removed = self.review.changes.removed.get(&index)?;
        Some(
            self.scale.body().v_flex().gap(self.scale.px(4.)).mt(self.scale.px(8.)).text_color(p.tertiary).children(
                removed.iter().map(|text| div().line_through().child(if text.is_empty() { " ".to_owned() } else { text.clone() })),
            ),
        )
    }

    pub(super) fn review_block(&self, index: usize, unit: AnyElement, p: Palette, cx: &mut Context<Self>) -> Div {
        let scale = self.scale;
        let mut row = div().w_full().relative().child(unit);
        if self.review.changes.added.contains(&index) {
            row = row.child(div().absolute().left(scale.px(-8.)).top_0().bottom_0().w(scale.px(3.)).rounded_full().bg(p.accent));
        }
        let issue = self.review.dots.get(&index);
        if issue.is_some() || self.review.uncovered.contains(&index) {
            let tip = issue.map_or_else(
                || t("agent.script.uncovered"),
                |ids| ids.iter().map(|&id| self.review.issues[id].message.as_str()).collect::<Vec<_>>().join("\n"),
            );
            let mut dot = div()
                .id(("script-review-dot", index))
                .absolute()
                .left(scale.px(-29.))
                .top(scale.px(1.))
                .size(scale.px(20.))
                .h_flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .when(issue.is_some_and(|ids| !ids.is_empty()) && !self.locked, |dot| dot.wash(p.alpha1))
                .child(div().size(scale.px(6.)).rounded_full().bg(if issue.is_some() { p.warning } else { p.disabled }))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
            if let Some(first) = issue.and_then(|ids| ids.first()).copied()
                && !self.locked
            {
                dot = dot
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.editable
                            && !this.locked
                            && let Some(item) = this.review.issues.get(first)
                        {
                            let bounds = Bounds::new(window.mouse_position(), size(px(1.), px(1.)));
                            cx.emit(EditorEvent::Issue(item.clone(), bounds));
                        }
                    }));
            }
            row = row.child(dot);
        }
        if let Some(scene) = self.review.scenes.get(&index) {
            let mut info = scale
                .caption()
                .h_flex()
                .items_center()
                .gap(scale.px(8.))
                .mt(scale.px(4.))
                .tabular()
                .text_color(p.tertiary)
                .child(duration_label(scene.seconds));
            if let Some(shot) = scene.first.clone() {
                let label = t_with(
                    "agent.script.sceneSegments",
                    &[("count", scene.segments.to_string()), ("duration", duration_label(scene.duration))],
                );
                info = info.child(
                    div()
                        .id(("script-scene-shot", index))
                        .text_color(p.accent)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(p.primary))
                        .child(label)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.editable && !this.unsaved {
                                cx.emit(EditorEvent::SceneShot(shot.clone()));
                            }
                        })),
                );
            }
            if scene.stale {
                info = info.child(
                    div()
                        .id(("script-scene-stale", index))
                        .text_color(p.warning)
                        .child(t("agent.script.sceneStale"))
                        .tooltip(|window, cx| Tooltip::new(t("agent.script.sceneStaleTip")).build(window, cx)),
                );
            }
            row = row.child(info);
        }
        row
    }
}
