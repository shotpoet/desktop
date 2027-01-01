//! 预设菜单锚定到光标，管理弹窗与填空输入独立处理焦点

use super::*;
use crate::canvas::live::action;
use crate::ui::wash::Wash as _;
use crate::ui::{dialog, popup::Placed};

fn preview(item: &Preset, p: Palette) -> Div {
    let sample = item.text.chars().take(150).collect::<String>().replace(['\r', '\n'], " ");
    div()
        .v_flex()
        .min_w_0()
        .flex_1()
        .gap(px(2.))
        .child(div().t_body().truncate().child(item.name.clone()))
        .child(div().t_caption().text_color(p.tertiary).truncate().child(sample))
}

fn anchored_panel(bounds: Bounds<Pixels>, body: impl IntoElement) -> AnyElement {
    deferred(Placed::new(bounds, Place::new(Side::Above, Align::Start, 8.).menu(), body)).with_priority(22).into_any_element()
}

impl Canvas {
    pub(in crate::canvas) fn preset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.inspector.presets.session.as_ref()?;
        if !session.valid(self, cx) || matches!(&session.stage, Stage::Fill(slot) if slot.content != session.editor.read(cx).content()) {
            self.inspector.presets.session = None;
            return None;
        }
        let p = cx.theme();
        match &session.stage {
            Stage::Pick { start, query, active, choices } => {
                let input = session.editor.read(cx);
                if !input.focus_handle(cx).is_focused(window)
                    || trigger(input).is_none_or(|(r, q)| r.start != *start || q != *query)
                    || (choices.is_empty() && session.error.is_none())
                {
                    return None;
                }
                let (anchor, _) = input.cursor_layout()?;
                let limit = anchor.top().max(window.viewport_size().height - anchor.bottom()) - px(48.);
                let mut list = div()
                    .id("canvas-presets")
                    .v_flex()
                    .max_h(limit.clamp(px(88.), px(360.)))
                    .overflow_y_scroll()
                    .track_scroll(&session.scroll);
                for (index, choice) in choices.iter().enumerate() {
                    let group = match choice {
                        Choice::Saved(_) if index == 0 => Some("composer.presets.saved"),
                        Choice::Builtin(_) if index == 0 || !matches!(choices[index - 1], Choice::Builtin(_)) => {
                            Some("composer.presets.builtin")
                        }
                        _ => None,
                    };
                    let mut row = div()
                        .id(("canvas-preset", index))
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .p(px(8.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .when(index == *active, |row| row.bg(p.surface_hover))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if let Some(Session { stage: Stage::Pick { active, choices, .. }, .. }) = &mut this.inspector.presets.session
                                && index < choices.len()
                                && *active != index
                            {
                                *active = index;
                                cx.notify();
                            }
                        }));
                    row = match choice {
                        Choice::Saved(item) => row.child(preview(item, p)),
                        Choice::Builtin(item) => row.child(preview(item, p)),
                        Choice::Save => row.t_body().child(icon("plus", 18, p.secondary)).child(t("composer.presets.save")),
                        Choice::Manage => row.t_body().child(icon("edit", 18, p.secondary)).child(t("composer.presets.manage")),
                    };
                    let selected = choice.clone();
                    list = list.child(
                        div()
                            .v_flex()
                            .flex_none()
                            .when_some(group, |d, label| {
                                d.child(div().px(px(8.)).py(px(4.)).t_caption().text_color(p.tertiary).child(t(label)))
                            })
                            .when(
                                index > 0 && matches!(choice, Choice::Save | Choice::Manage) && !matches!(choices[index - 1], Choice::Save),
                                |d| d.child(menu::separator(p)),
                            )
                            .child(row.on_click(cx.listener(move |this, _, window, cx| this.choose_preset(selected.clone(), window, cx)))),
                    );
                }
                if let Some(error) = &session.error {
                    list = list.child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .p(px(6.))
                            .child(div().flex_1().t_caption().text_color(p.warning).child(error.clone()))
                            .child(
                                action("preset-retry", "sync", "common.retry", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.load_presets(cx))),
                            ),
                    );
                }
                let body = menu::card(p)
                    .id("canvas-preset-popup")
                    .w(px(320.))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| this.dismiss_preset(window, cx)))
                    .child(list);
                Some(anchored_panel(anchor, body))
            }
            Stage::Fill(slot) => {
                let body = menu::card(p)
                    .id("preset-slot")
                    .w(px(280.))
                    .gap(px(6.))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| this.fill_slot(None, false, false, window, cx)))
                    .child(div().px(px(8.)).pt(px(4.)).t_caption().text_color(p.tertiary).truncate().child(slot.item.name.clone()))
                    .child(field::input(&slot.field, window, cx))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .when(!slot.item.value.is_empty(), |row| {
                                row.child(
                                    button::outline("reset-slot", t("composer.slot.reset"))
                                        .small()
                                        .on_click(cx.listener(|this, _, window, cx| this.fill_slot(None, true, true, window, cx))),
                                )
                            })
                            .child(div().flex_1())
                            .when(fill::items(&slot.content).len() > 1, |row| {
                                row.child(
                                    action("next-slot", "chevron-right", "composer.slot.next", p)
                                        .on_click(cx.listener(|this, _, window, cx| this.fill_slot(Some(false), false, true, window, cx))),
                                )
                            })
                            .child(
                                button::primary("set-slot", t("common.confirm"))
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| this.fill_slot(None, false, true, window, cx))),
                            ),
                    );
                Some(anchored_panel(slot.anchor, body))
            }
            _ => Some(self.preset_modal(session, window, cx)),
        }
    }

    fn preset_modal(&self, session: &Session, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let size = window.viewport_size();
        let mut panel = menu::card(p)
            .id("manage-presets")
            .track_focus(&session.focus)
            .w(px(480.).min(size.width - px(32.)))
            .max_h(px(640.).min(size.height - px(32.)))
            .p(px(24.))
            .gap(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let title = match &session.stage {
            Stage::Form(form) => t(if form.original.is_some() { "composer.presets.edit" } else { "composer.presets.create" }),
            Stage::Delete(item) => t_with("composer.presets.deleteTitle", &[("name", item.name.clone())]),
            _ => t("composer.presets.title"),
        };
        let list = matches!(session.stage, Stage::List);
        let busy = session.writing || self.closing;
        let heading = div().h_flex().items_center().gap(px(6.)).child(div().flex_1().min_w_0().t_title().child(title)).when(list, |head| {
            head.child(
                action("refresh-presets", "sync", "canvasLibrary.refresh", p).on_click(cx.listener(|this, _, _, cx| this.load_presets(cx))),
            )
            .child(button::outline("add-preset", t("composer.presets.create")).small().on_click(cx.listener(|this, _, window, cx| {
                this.preset_form(None, true, window, cx);
            })))
            .child(
                action("close-presets", "close", "common.close", p)
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss_preset(window, cx))),
            )
        });
        panel = panel.child(heading);
        if let Some(team) = &self.store.read(cx).account.workspace {
            let name = if team.name.is_empty() { &team.key } else { &team.name };
            panel = panel.child(div().t_caption().text_color(p.tertiary).child(t_with("common.teamShared", &[("team", name.clone())])));
        }
        let mut actions = div().h_flex().gap(px(8.)).justify_end().child(
            button::outline("preset-cancel", t("common.cancel"))
                .disabled(self.closing)
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_preset(window, cx))),
        );
        match &session.stage {
            Stage::List => {
                if session.request.is_some() {
                    panel = panel.child(div().t_caption().text_color(p.tertiary).child(t("canvas.addTo.loading")));
                } else if session.saved.is_empty() && session.error.is_none() {
                    panel = panel.child(div().p(px(20.)).t_small().text_color(p.tertiary).child(t("composer.presets.empty")));
                }
                let rows = session.saved.iter().enumerate().map(|(index, item)| {
                    let edit = item.clone();
                    let remove = item.clone();
                    div()
                        .id(("saved-row", index))
                        .flex_none()
                        .h_flex()
                        .items_center()
                        .rounded(px(10.))
                        .gap(px(4.))
                        .p(px(6.))
                        .wash(p.surface_hover)
                        .child(
                            div()
                                .id(("saved-preset", index))
                                .min_w_0()
                                .flex_1()
                                .h_flex()
                                .cursor_pointer()
                                .child(preview(item, p))
                                .on_click(cx.listener(move |this, _, window, cx| this.preset_form(Some(edit.clone()), true, window, cx))),
                        )
                        .child(action(("edit-preset", index), "edit", "composer.presets.edit", p).on_click({
                            let edit = item.clone();
                            cx.listener(move |this, _, window, cx| this.preset_form(Some(edit.clone()), true, window, cx))
                        }))
                        .child(action(("delete-preset", index), "delete", "composer.presets.delete", p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(session) = &mut this.inspector.presets.session
                                    && matches!(session.stage, Stage::List)
                                {
                                    session.request = None;
                                    session.error = None;
                                    session.stage = Stage::Delete(remove.clone());
                                    cx.notify();
                                }
                            },
                        )))
                });
                panel = panel.child(div().id("saved-presets").v_flex().min_h_0().max_h(px(450.)).overflow_y_scroll().children(rows));
            }
            Stage::Form(form) => {
                let count = form.text.read(cx).value().encode_utf16().count();
                panel = panel
                    .child(div().t_caption().text_color(p.tertiary).child(t("composer.presets.name")))
                    .child(gpui_kit::component::input::Input::new(&form.name).disabled(busy))
                    .child(div().t_caption().text_color(p.tertiary).child(t("composer.presets.text")))
                    .child(Textarea::new(&form.text).disabled(busy).h(px(176.).min(size.height * 0.3)))
                    .child(div().t_caption().text_color(if count > 8000 { p.warning } else { p.tertiary }).child(if count > 8000 {
                        t_with("errors.library.presetTextLong", &[("count", "8000".to_owned())])
                    } else {
                        t("composer.presets.blanks")
                    }));
                let label = if form.conflict { "composer.presets.saveAsNew" } else { "common.save" };
                actions = actions.child(
                    button::primary("submit-preset", t(label))
                        .busy(busy)
                        .disabled(busy || !form.ready(cx))
                        .on_click(cx.listener(|this, _, window, cx| this.write_preset(window, cx))),
                );
            }
            Stage::Delete(_) => {
                panel = panel.child(div().t_body().text_color(p.secondary).child(t("composer.presets.deleteText")));
                actions = actions.child(
                    button::danger("confirm-preset-deletion", t("common.delete"))
                        .busy(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.write_preset(window, cx))),
                );
            }
            _ => {}
        }
        panel = panel
            .when_some(session.error.clone(), |d, error| d.child(div().t_small().text_color(p.warning).child(error)))
            .when(!list, |d| d.child(actions));
        let weak = cx.weak_entity();
        dialog::modal(window, p, panel, move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.dismiss_preset(window, cx));
        })
    }
}
