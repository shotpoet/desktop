//! 粗剪完成后可在原方案与粗剪方案间切换，列表显示生成时保留和裁掉的片段

use super::*;
use crate::stages::editing::{CutView, Menu};
use crate::store::editing::rough::{Clip, Compare};
use shotpoet_editor::SourceKind;

fn seconds(value: f64) -> String {
    t_with("canvas.cut.roughSeconds", &[("count", ((value * 10.).round() / 10.).to_string())])
}

impl EditingStage {
    pub(in crate::stages::editing) fn watch_comparisons(store: &Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(store, window, |this, _, _: &Compare, window, cx| {
            if this.cut_view != CutView::Closed
                && this.menu.is_none()
                && this.gesture.is_none()
                && this.export_dialog.is_none()
                && this.erase.is_none()
            {
                this.menu = Some(Menu::Compare);
                cx.on_next_frame(window, |_, _, cx| cx.notify());
                cx.notify();
            }
        })
        .detach();
    }

    pub(in crate::stages::editing) fn compare_button(&self, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        self.store.read(cx).rough_comparison()?;
        let label = t("canvas.cut.changes.title");
        let open = matches!(self.menu, Some(Menu::Compare));
        Some(
            pill("cut-compare", open, p)
                .role(Role::Button)
                .aria_label(label.clone())
                .tip(label.clone())
                .child(icon("replace", 16, p.secondary))
                .when(self.compact_cut_tools(), |button| button.px(px(8.)).flex_none())
                .when(!self.compact_cut_tools(), |button| button.child(div().min_w_0().truncate().child(label)))
                .child(self.measure("pill:compare"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = (!open).then_some(Menu::Compare);
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    pub(in crate::stages::editing) fn comparison_menu(&self, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let Some(pair) = store.rough_comparison() else { return vec![] };
        let shown = store.current_edit_ref().is_some_and(|edit| edit.key == pair.key);
        let choices = vec![
            (format!("{} · {}", t("canvas.cut.changes.before"), seconds(pair.before)), !shown, false),
            (format!("{} · {}", t("canvas.cut.changes.after"), seconds(pair.after)), shown, false),
        ];
        let key = pair.key.clone();
        let target = self.store.clone();
        let tabs = segmented("compare-cuts", p, choices, move |index, _, cx| {
            target.update(cx, |store, cx| {
                let Some(pair) = store.rough_comparison().filter(|pair| pair.key == key) else { return };
                let chosen = if index == 0 { &pair.origin } else { &pair.key };
                if store.current_edit_ref().is_some_and(|edit| edit.key != *chosen) {
                    let chosen = chosen.clone();
                    store.choose_edit(&chosen, cx);
                }
            });
        });
        let group = |title: &str, clips: &[Clip]| {
            div()
                .v_flex()
                .gap_2()
                .flex_none()
                .child(
                    div()
                        .h_flex()
                        .gap(px(6.))
                        .t_caption()
                        .text_color(p.tertiary)
                        .child(t(title))
                        .child(div().text_color(p.disabled).child(clips.len().to_string())),
                )
                .children(clips.iter().map(|clip| clip_row(store, clip, p)))
                .into_any_element()
        };
        let mut rows = vec![div().flex_none().child(tabs).into_any_element(), group("canvas.cut.changes.kept", &pair.kept)];
        if !pair.removed.is_empty() {
            rows.push(group("canvas.cut.changes.removed", &pair.removed));
        }
        rows
    }
}

fn clip_row(store: &AppStore, clip: &Clip, p: Palette) -> Div {
    let item = &clip.item;
    let board = store.board.as_ref();
    let source = board.and_then(|board| board.source_of(item));
    let image = source.as_ref().and_then(|source| store.image(&source.src));
    let fallback = if source.is_some_and(|source| source.kind == SourceKind::Image) { "type-image" } else { "type-video" };
    let label = store.clip_title(item).map(str::to_owned).unwrap_or_else(|| t("agent.editing.library"));
    let from = t_with("canvas.cut.changes.from", &[("number", clip.number.to_string())]);
    let note = if clip.whole - clip.seconds > 0.05 {
        format!("{from} · {} → {}", seconds(clip.whole), seconds(clip.seconds))
    } else {
        format!("{from} · {}", seconds(clip.seconds))
    };

    div()
        .h_flex()
        .items_center()
        .gap_2()
        .flex_none()
        .child(
            div()
                .size(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(p.surface_hover)
                .overflow_hidden()
                .child(match image {
                    Some(data) => img(data).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                    None => icon(fallback, 16, p.tertiary).into_any_element(),
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .v_flex()
                .child(div().truncate().t_body().text_color(p.primary).child(label))
                .child(div().truncate().t_caption().text_color(p.tertiary).child(note)),
        )
        .when(clip.moved, |row| {
            row.child(
                div()
                    .flex_none()
                    .rounded(px(5.))
                    .px_2()
                    .bg(p.surface_hover)
                    .t_caption()
                    .text_color(p.accent)
                    .child(t("canvas.cut.changes.moved")),
            )
        })
}
