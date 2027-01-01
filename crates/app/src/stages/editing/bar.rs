//! 顶栏（集、方案、成片版本、分享与导出）与弹层（菜单、确认框、提示）

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::Edit;

use super::widgets::{Tip as _, inset_ring, pill};
use super::{Choice, Dialog, EditingStage, Menu, PickCallback};
use crate::i18n::{Language, language, t, t_with};
use crate::store::editing::edit_id;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

fn episode_tag(number: i64) -> String {
    format!("EP {number:02}")
}

fn cut_time(timestamp: i64) -> Option<String> {
    let time = chrono::DateTime::from_timestamp_millis(timestamp)?.with_timezone(&chrono::Local);
    let format = if language() == Language::Es { "%-d/%-m %H:%M" } else { "%-m/%-d %H:%M" };
    Some(time.format(format).to_string())
}

/// 菜单里的一行：高 36、圆角 12，选中项 `surface-hover` 底
pub fn menu_row(id: impl Into<ElementId>, selected: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .h(px(36.))
        .items_center()
        .gap_2()
        .px_2()
        .rounded(px(12.))
        .t_body()
        .text_color(p.primary)
        .cursor_pointer()
        .when(selected, |row| row.bg(p.surface_hover))
        .hover(move |style| style.bg(p.surface_hover))
}

fn menu_separator(p: Palette) -> Div {
    div().mx_2().my_2().h(px(1.)).bg(p.surface_hover)
}

impl EditingStage {
    /// 顶栏：高 52，集、方案、成片版本、分享与导出
    pub(super) fn render_bar(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let board = store.board.clone();
        let scope = store.editing_scope();
        let edits = store.scope_edits();
        let current = store.current_edit();
        let (timeline, layout) = self.snapshot(cx);
        let Some(board) = board else { return div().into_any_element() };

        let narrow = self.bounds_of("body").is_some_and(|bounds| f32::from(bounds.size.width) < 768.);
        let compact = narrow && cx.global::<crate::editors::Settings>().tool != crate::editors::Tool::ShotPoet;
        let episode = board.episodes.iter().find(|episode| episode.key == scope);
        let scope_label = match episode {
            Some(episode) if compact => episode_tag(episode.number),
            Some(episode) => format!(
                "{}{}",
                episode_tag(episode.number),
                if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) }
            ),
            None => t("agent.editing.collection"),
        };
        let open = |menu: &Option<Menu>, which: fn(&Menu) -> bool| menu.as_ref().is_some_and(which);
        let menu = self.menu.clone();

        let scope_pill = pill("scope-pill", open(&menu, |menu| matches!(menu, Menu::Scope)), p)
            .when(compact, |d| d.px_2().gap_1())
            .tip(t("agent.editing.episodes"))
            .child(div().min_w_0().truncate().child(scope_label))
            .child(icon("chevron-down", 16, p.secondary))
            .child(self.measure("pill:scope"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = Some(Menu::Scope);
                cx.notify();
            }));

        let collection = scope.is_empty();
        let cuts_pill = (!(collection && edits.is_empty())).then(|| {
            pill("cuts-pill", open(&menu, |menu| matches!(menu, Menu::Cuts)), p)
                .when(compact, |d| d.px_2().gap_1())
                .when(!compact, |d| d.child(icon("layers", 16, p.secondary)))
                .child(div().min_w_0().truncate().child(current.as_ref().map_or_else(|| t("agent.editing.cuts"), |edit| edit.name.clone())))
                .child(icon("chevron-down", 16, p.secondary))
                .child(self.measure("pill:cuts"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = Some(Menu::Cuts);
                    this.renaming = None;
                    this.store.update(cx, |store, cx| {
                        if store.canvas_board.is_some() && store.account.workspace.is_some() && !store.editing.playing {
                            store.refresh_canvas_cuts(cx);
                        }
                    });
                    cx.notify();
                }))
        });

        let share_enabled = current.as_ref().is_some_and(|edit| !super::VersionMenu::versions(store, &edit.key, &edit.episode).is_empty());
        let show_versions = !compact || share_enabled;
        let version_pill = (current.is_some() && show_versions).then(|| self.version_menu.clone());
        let export_enabled = current.is_some() && layout.duration > 0.0;

        let share = div()
            .id("share")
            .h_flex()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .gap_2()
            .items_center()
            .rounded(px(10.))
            .bg(p.surface)
            .t_body_strong()
            .shadow(vec![inset_ring(p.alpha2)])
            .text_color(if share_enabled { p.primary } else { p.disabled })
            .when(share_enabled, |button| button.cursor_pointer().hover(move |style| style.shadow(vec![inset_ring(p.border)])))
            .child(icon("share", 20, if share_enabled { p.primary } else { p.disabled }))
            .when(!narrow, |button| button.child(t("agent.editing.share")))
            .when(narrow, |button| button.px(px(6.)))
            .when(share_enabled, |button| {
                button.on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.editing.share_requests += 1;
                        cx.notify();
                    });
                }))
            });

        let export = div()
            .id("export")
            .h_flex()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .gap_2()
            .items_center()
            .rounded(px(10.))
            .bg(p.primary)
            .t_body_strong()
            .text_color(p.inverse)
            .when(!export_enabled, |button| button.opacity(0.48))
            .when(export_enabled, |button| button.cursor_pointer().hover(|style| style.opacity(0.9)))
            .child(icon("download", 20, p.inverse))
            .when(!narrow, |button| button.child(t("agent.editing.export")))
            .when(narrow, |button| button.px(px(6.)))
            .when(export_enabled, |button| {
                button.on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        if store.canvas_board.is_some() {
                            store.ensure_canvas_edit(
                                |store, _, cx| {
                                    store.editing.export_requests += 1;
                                    cx.notify();
                                },
                                cx,
                            );
                            return;
                        }
                        store.flush_all(cx);
                        store.editing.export_requests += 1;
                        cx.notify();
                    });
                }))
            });

        let canvas = store.canvas_board.is_some();
        let export =
            self.editor_actions(export, current.is_some() && timeline.tracks.iter().any(|track| !track.items.is_empty()), narrow, p, cx);
        let export = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_none()
            .when(current.is_some(), |buttons| {
                buttons.child(
                    div()
                        .id("open-studio")
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .h(px(32.))
                        .px_2()
                        .rounded(px(10.))
                        .bg(p.accent)
                        .text_color(p.inverse)
                        .t_body_strong()
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .tip(t("studio.title"))
                        .child(icon("agent-editing", 18, p.inverse))
                        .when(!narrow, |d| d.child(t("studio.title")))
                        .on_click(cx.listener(|this, _, window, cx| crate::studio::open(this.store.clone(), window, cx))),
                )
            })
            .child(export)
            .into_any_element();
        if canvas {
            return self.cut_bar(cuts_pill.map(IntoElement::into_any_element), export, p, cx);
        }
        div()
            .h_flex()
            .h(px(52.))
            .flex_none()
            .px_4()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(p.alpha2)
            .child(scope_pill)
            .children(cuts_pill)
            .children(version_pill)
            .child(div().flex_1().min_w_0())
            .when(show_versions, |bar| bar.child(share))
            .child(export)
            .into_any_element()
    }

    pub(super) fn finish_rename(&mut self, event: Option<&InputEvent>, cx: &mut Context<Self>) {
        let Some(target) = self.renaming.take() else { return };
        if event.is_some() || target.restored {
            let explicit = matches!(event, Some(InputEvent::PressEnter { .. }));
            let name = self.name_input.read(cx).value().trim().to_owned();
            self.store.update(cx, |store, cx| {
                let Some(edit) = store.scope_edits().into_iter().find(|edit| store.cut_matches(edit, &target.id)) else {
                    store.notify_editing(t("canvasCuts.review"), false, cx);
                    return;
                };
                let id = edit_id(&edit);
                store.editing.cut_name_drafts.remove(&id);
                if name.is_empty() || name == target.original || name == edit.name {
                    return;
                }
                if edit.name != target.original || (target.restored && !explicit) {
                    store.editing.cut_name_drafts.insert(id, name);
                    if edit.name != target.original {
                        store.notify_editing(t("canvas.history.renameConflict"), false, cx);
                    }
                    return;
                }
                store.rename_cut(edit, name, cx);
            });
        }

        self.menu = None;
        cx.notify();
    }

    /// 弹出的菜单：锚在触发按钮下方，点击遮罩关闭
    pub(super) fn render_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.clone()?;
        let compare = matches!(menu, Menu::Compare);
        let color = matches!(menu, Menu::Color(_));
        if compare && self.store.read(cx).rough_comparison().is_none() {
            self.menu = None;
            return None;
        }
        let anchor = match &menu {
            Menu::Scope => "pill:scope".to_owned(),
            Menu::Cuts => "pill:cuts".to_owned(),
            Menu::Updates => "pill:updates".to_owned(),
            Menu::Compare => "pill:compare".to_owned(),
            Menu::Choice(choice) => choice.anchor.clone(),
            Menu::Color(pick) => pick.anchor.clone(),
            Menu::Library => "material-add".to_owned(),
        };
        let bounds = self.bounds_of(&anchor)?;
        let position = point(bounds.origin.x, bounds.origin.y + bounds.size.height + px(4.));

        let (width, body) = match menu {
            Menu::Scope => (256., self.scope_menu(p, cx)),
            Menu::Cuts => (320., self.cuts_menu(p, cx)),
            Menu::Updates => (320., self.updates_menu(p, cx)),
            Menu::Compare => (360., self.comparison_menu(p, cx)),
            Menu::Choice(choice) => (f32::from(bounds.size.width).max(120.), self.choice_menu(choice, p, cx)),
            Menu::Color(pick) => (232., self.color_menu(&pick, p, cx)),
            Menu::Library => (320., self.library_menu(p, cx)),
        };

        let panel = div()
            .id("menu-panel")
            .v_flex()
            .w(px(width))
            .max_h(px(420.))
            .overflow_y_scroll()
            .p_2()
            .when(compare, |panel| {
                panel
                    .w(px(width).min(self.last_size.width - px(32.)))
                    .max_h(px(480.).min(self.last_size.height - px(32.)))
                    .p_3()
                    .gap_3()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.focus.focus(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
            })
            .when(color, |panel| panel.p_3().gap_3())
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .children(body);

        Some(
            deferred(
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.finish_rename(None, cx);
                            this.menu = None;
                            cx.notify();
                        }),
                    )
                    .child(anchored().position(position).snap_to_window_with_margin(px(16.)).child(panel)),
            )
            .with_priority(10)
            .into_any_element(),
        )
    }

    fn scope_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let Some(board) = store.board.as_ref() else { return Vec::new() };
        let current = store.editing_scope();
        let mut episodes: Vec<_> = board.episodes.iter().collect();

        episodes.sort_by_key(|episode| episode.number);

        let mut rows: Vec<AnyElement> = Vec::new();
        let entries: Vec<(String, String)> = episodes
            .into_iter()
            .map(|episode| {
                (
                    episode.key.clone(),
                    format!(
                        "{}{}",
                        episode_tag(episode.number),
                        if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) }
                    ),
                )
            })
            .collect();

        for (key, label) in entries {
            rows.push(self.scope_row(&key, label, key == current && !current.is_empty(), p, cx));
        }

        rows.push(menu_separator(p).into_any_element());
        rows.push(self.scope_row("", t("agent.editing.collection"), current.is_empty(), p, cx));
        rows
    }

    fn scope_row(&self, key: &str, label: String, selected: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = key.to_owned();

        menu_row(SharedString::from(format!("scope-{key}")), selected, p)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(selected, |row| row.child(icon("check", 16, p.accent)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.scroll = point(0., 0.);
                this.store.update(cx, |store, cx| store.set_editing_scope(&key, cx));
            }))
            .into_any_element()
    }

    fn cuts_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let edits = store.scope_edits();
        let current = store.current_edit();
        let mut rows: Vec<AnyElement> = Vec::new();

        for edit in &edits {
            let selected = current.as_ref().is_some_and(|current| edit_id(current) == edit_id(edit));

            if self.renaming.as_ref().is_some_and(|target| store.cut_matches(edit, &target.id)) {
                rows.push(
                    div()
                        .h_flex()
                        .h(px(36.))
                        .w_full()
                        .px_3()
                        .items_center()
                        .rounded(px(12.))
                        .bg(p.surface_hover)
                        .shadow(vec![inset_ring(p.border_strong)])
                        .t_body()
                        .text_color(p.primary)
                        .child(Input::new(&self.name_input).appearance(false).w_full())
                        .into_any_element(),
                );
                continue;
            }

            let id = edit_id(edit);
            let target = id.clone();
            let original = edit.name.clone();
            let rename = div()
                .id(SharedString::from(format!("cut-rename-{id}")))
                .flex_none()
                .flex()
                .size(px(28.))
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .hover(|style| style.bg(p.surface_pressed))
                .tip(t("agent.editing.renameCut"))
                .child(icon("edit", 16, p.secondary))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let draft = this.store.read(cx).editing.cut_name_drafts.get(&target).cloned();
                    this.renaming = Some(super::CutRename { id: target.clone(), original: original.clone(), restored: draft.is_some() });
                    let value = draft.unwrap_or_else(|| original.clone());
                    this.name_input.update(cx, |input, cx| {
                        input.set_value(value, window, cx);
                        input.focus(window, cx);
                    });
                    window.dispatch_action(Box::new(gpui_kit::component::input::SelectAll), cx);
                    cx.notify();
                }));

            rows.push(
                menu_row(SharedString::from(format!("cut-{id}")), selected, p)
                    .child(div().flex_1().min_w_0().truncate().px_1().child(edit.name.clone()))
                    .when(selected, |row| row.child(icon("check", 16, p.accent)))
                    .when_some(edit.created_at.filter(|ms| *ms > 0).and_then(cut_time), |row, time| {
                        row.child(div().flex_none().t_caption().text_color(p.tertiary).child(time))
                    })
                    .child(rename)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        if !selected {
                            this.scroll = point(0., 0.);
                            this.store.update(cx, |store, cx| store.choose_edit(&id, cx));
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        rows.push(menu_separator(p).into_any_element());

        let action = |id: &'static str, name: &'static str, label: String, p: Palette| {
            menu_row(id, false, p).child(icon(name, 16, p.secondary)).child(div().flex_1().min_w_0().truncate().child(label))
        };

        rows.push(
            action("cut-new", "plus", t("agent.editing.newCut"), p)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.store.update(cx, |store, cx| store.create_cut(None, None, cx));
                }))
                .into_any_element(),
        );

        if let Some(edit) = current {
            let duplicate = edit.clone();

            rows.push(
                action("cut-duplicate", "copy", t("agent.editing.duplicateCut"), p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        let name = this.store.read(cx).cut_copy_name(&duplicate);
                        let timeline = duplicate.timeline.clone();
                        this.store.update(cx, |store, cx| store.create_cut(Some(name), Some(timeline), cx));
                    }))
                    .into_any_element(),
            );

            if !edit.key.is_empty() {
                rows.push(
                    action("cut-delete", "delete", t("agent.editing.deleteCut"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.dialog = Some(Dialog::DeleteCut);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }

        rows
    }

    fn choice_menu(&mut self, choice: Choice, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        choice
            .options
            .iter()
            .enumerate()
            .map(|(index, (label, value))| {
                let selected = *value == choice.current;
                let value = value.clone();
                let pick = choice.on_pick.clone();

                menu_row(SharedString::from(format!("choice-{index}")), selected, p)
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .when(selected, |row| row.child(icon("check", 16, p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        pick(this, &value, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// 下拉选择：选项为 `(显示名, 值)`，选中后调用 `on_pick`
    pub(super) fn select_field(
        &self,
        id: &str,
        options: Vec<(String, String)>,
        current: String,
        p: Palette,
        on_pick: impl Fn(&mut EditingStage, &str, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = options.iter().find(|(_, value)| *value == current).map(|(label, _)| label.clone()).unwrap_or_default();
        let anchor = format!("select:{id}");
        let on_pick: PickCallback = Rc::new(on_pick);
        let choice = Choice { anchor: anchor.clone(), options, current, on_pick };

        div()
            .id(SharedString::from(anchor.clone()))
            .relative()
            .h_flex()
            .h(px(36.))
            .w_full()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .rounded(px(12.))
            .bg(p.surface_hover)
            .t_body()
            .text_color(p.primary)
            .cursor_pointer()
            .child(div().min_w_0().truncate().child(label))
            .child(icon("chevron-down", 16, p.secondary))
            .child(self.measure(&anchor))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = Some(Menu::Choice(choice.clone()));
                cx.notify();
            }))
            .into_any_element()
    }

    /// 打开待显示的确认框：统一用 `ui::dialog::confirm`
    pub(super) fn show_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else { return };
        let store = self.store.read(cx);
        let edit: Option<Edit> = store.current_edit();
        let cut = store.canvas_board.as_ref().and(edit.as_ref()).map(|e| (e.key.clone(), e.revision));
        let layout_duration = self.snapshot(cx).1.duration;
        let quote = store.editing.quote.clone();
        let rate = quote.as_ref().map_or(0, |q| q.credits_per_minute);
        let pending = store.pending_transcription().map(str::to_owned);
        let entity = self.store.clone();

        let (title, text, ok, danger) = match dialog {
            Dialog::DeleteCut => (
                t("agent.editing.deleteCutTitle"),
                t_with("agent.editing.deleteCutText", &[("name", edit.as_ref().map(|edit| edit.name.clone()).unwrap_or_default())]),
                t("agent.editing.deleteCut"),
                true,
            ),
            Dialog::Transcribe if pending.is_some() => {
                (t("canvasCuts.speechResume"), t("canvasCuts.speechConfirm"), t("canvasCuts.speechWrite"), false)
            }
            Dialog::Transcribe => {
                let credits =
                    quote.map_or(0, |quote| ((layout_duration / 60.0) * quote.credits_per_minute as f64 - 1e-9).ceil().max(1.0) as i64);

                (
                    t("agent.editing.transcribeTitle"),
                    t_with(
                        "agent.editing.transcribeText",
                        &[("seconds", format!("{}", layout_duration.round() as i64)), ("credits", credits.to_string())],
                    ),
                    t_with("agent.editing.transcribeConfirm", &[("credits", credits.to_string())]),
                    false,
                )
            }
        };

        crate::ui::dialog::confirm(
            cx,
            crate::ui::dialog::Confirm {
                title: title.into(),
                text: text.into(),
                ok: ok.into(),
                danger,
                on_ok: Rc::new(move |_, cx| match dialog {
                    Dialog::DeleteCut => entity.update(cx, |store, cx| {
                        if let Some((key, revision)) = &cut
                            && !store.current_edit().is_some_and(|e| e.key == *key && e.revision == *revision)
                        {
                            store.notify_editing(t("canvasCuts.review"), false, cx);
                            return;
                        }
                        store.delete_cut(cx);
                    }),
                    Dialog::Transcribe => {
                        if let Some(edit) = &edit {
                            entity.update(cx, |store, cx| store.transcribe(edit, layout_duration, rate, pending.as_deref(), cx));
                        }
                    }
                }),
            },
        );
    }
}
