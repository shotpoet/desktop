//! 顶栏（集、方案、成片版本、分享与导出）与弹层（菜单、确认框、提示）

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::Edit;

use super::widgets::{Tip as _, inset_ring, pill};
use super::{Choice, Dialog, EditingStage, Menu};
use crate::i18n::{t, t_with};
use crate::store::editing::edit_id;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

fn episode_tag(number: i64) -> String {
    format!("EP {number:02}")
}

/// 菜单里的一行：高 36、圆角 12，选中项 `surface-hover` 底
pub fn menu_row(id: impl Into<ElementId>, selected: bool, p: Palette) -> Stateful<Div> {
    div().id(id).h_flex().h(px(36.)).items_center().gap_2().px_2().rounded(px(12.)).t_body().text_color(p.primary).cursor_pointer().when(selected, |row| row.bg(p.surface_hover)).hover(move |style| style.bg(p.surface_hover))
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
        let versions = self.versions(cx);
        let (timeline, layout) = self.snapshot(cx);
        let _ = timeline;
        let Some(board) = board else { return div().into_any_element() };

        let episode = board.episodes.iter().find(|episode| episode.key == scope);
        let scope_label = match episode {
            Some(episode) => format!("{}{}", episode_tag(episode.number), if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) }),
            None => t("agent.editing.collection"),
        };
        let open = |menu: &Option<Menu>, which: fn(&Menu) -> bool| menu.as_ref().is_some_and(which);
        let menu = self.menu.clone();

        let scope_pill = pill("scope-pill", open(&menu, |menu| matches!(menu, Menu::Scope)), p)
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
                .child(icon("layers", 16, p.secondary))
                .child(div().min_w_0().truncate().child(current.as_ref().map_or_else(|| t("agent.editing.cuts"), |edit| edit.name.clone())))
                .child(icon("chevron-down", 16, p.secondary))
                .child(self.measure("pill:cuts"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = Some(Menu::Cuts);
                    this.renaming = false;
                    cx.notify();
                }))
        });

        let version_pill = current.is_some().then(|| {
            let store = self.store.read(cx);
            let label = match store.editing.version.as_ref().and_then(|key| versions.iter().find(|item| &item.key == key)) {
                Some(version) => self.version_label(version, &versions),
                None if versions.is_empty() => t("agent.editing.noExport"),
                None => t("agent.editing.sequence"),
            };

            pill("versions-pill", open(&menu, |menu| matches!(menu, Menu::Versions)), p)
                .child(div().min_w_0().truncate().child(label))
                .child(icon("chevron-down", 16, p.secondary))
                .child(self.measure("pill:versions"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = Some(Menu::Versions);
                    cx.notify();
                }))
        });

        // 顶栏宽度不足 768 时分享与导出只显示图标
        let narrow = self.bounds_of("body").is_some_and(|bounds| f32::from(bounds.size.width) < 768.0);
        let share_enabled = !versions.is_empty();
        let export_enabled = current.is_some() && layout.duration > 0.0;

        let share = div()
            .id("share")
            .h_flex()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .gap_2()
            .items_center()
            .rounded_full()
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
            .rounded_full()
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
                        store.flush_all(cx);
                        store.editing.export_requests += 1;
                        cx.notify();
                    });
                }))
            });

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
            .child(share)
            .child(export)
            .into_any_element()
    }

    /// 这套方案的成片版本（新的在前）
    pub(super) fn versions(&self, cx: &App) -> Vec<shotpoet_editor::Export> {
        let store = self.store.read(cx);
        let (Some(board), Some(edit)) = (store.board.as_ref(), store.current_edit()) else { return Vec::new() };

        let mut versions: Vec<_> = board
            .exports
            .iter()
            .filter(|item| item.status == "done" && (item.edit.as_deref() == Some(edit.key.as_str()) || (item.edit.is_none() && item.episode == edit.episode)))
            .cloned()
            .collect();

        versions.sort_by_key(|item| std::cmp::Reverse(item.number));
        versions
    }

    pub(super) fn version_label(&self, version: &shotpoet_editor::Export, versions: &[shotpoet_editor::Export]) -> String {
        let key = if versions.first().is_some_and(|first| first.key == version.key) { "agent.editing.current" } else { "agent.editing.version" };

        t_with(key, &[("version", version.number.to_string())])
    }

    pub(super) fn finish_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        if !self.renaming {
            return;
        }

        self.renaming = false;

        let name = self.name_input.read(cx).value().to_string();

        if commit && !name.trim().is_empty() {
            self.store.update(cx, |store, cx| store.rename_cut(name, cx));
        }

        self.menu = None;
        cx.notify();
    }

    /// 弹出的菜单：锚在触发的胶囊下方，点击遮罩关闭
    pub(super) fn render_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.clone()?;
        let anchor = match &menu {
            Menu::Scope => "pill:scope".to_owned(),
            Menu::Cuts => "pill:cuts".to_owned(),
            Menu::Versions => "pill:versions".to_owned(),
            Menu::Choice(choice) => choice.anchor.clone(),
        };
        let bounds = self.bounds_of(&anchor)?;
        let position = point(bounds.origin.x, bounds.origin.y + bounds.size.height + px(4.));

        let (width, body) = match menu {
            Menu::Scope => (256., self.scope_menu(p, cx)),
            Menu::Cuts => (288., self.cuts_menu(p, cx)),
            Menu::Versions => (320., self.versions_menu(p, cx)),
            Menu::Choice(choice) => (f32::from(bounds.size.width).max(120.), self.choice_menu(choice, p, cx)),
        };

        let panel = div().id("menu-panel").v_flex().w(px(width)).max_h(px(420.)).overflow_y_scroll().p_2().rounded(px(20.)).bg(p.surface).shadow(p.popover()).occlude().children(body);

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
                            this.finish_rename(false, cx);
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
            .map(|episode| (episode.key.clone(), format!("{}{}", episode_tag(episode.number), if episode.title.is_empty() { String::new() } else { format!(" · {}", episode.title) })))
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

            if self.renaming && selected {
                rows.push(div().h_flex().h(px(36.)).w_full().px_3().items_center().rounded(px(12.)).bg(p.surface_hover).shadow(vec![inset_ring(p.border_strong)]).t_body().text_color(p.primary).child(Input::new(&self.name_input).appearance(false).w_full()).into_any_element());
                continue;
            }

            let id = edit_id(edit);

            rows.push(
                menu_row(SharedString::from(format!("cut-{id}")), selected, p)
                    .child(div().flex_1().min_w_0().truncate().px_1().child(edit.name.clone()))
                    .when(selected, |row| row.child(icon("check", 16, p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.scroll = point(0., 0.);
                        this.store.update(cx, |store, cx| store.choose_edit(&id, cx));
                    }))
                    .into_any_element(),
            );
        }

        rows.push(menu_separator(p).into_any_element());

        let action = |id: &'static str, name: &'static str, label: String, p: Palette| menu_row(id, false, p).child(icon(name, 16, p.secondary)).child(div().flex_1().min_w_0().truncate().child(label));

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
                        let name = t_with("agent.editing.copyName", &[("name", duplicate.name.clone())]);
                        let timeline = duplicate.timeline.clone();
                        this.store.update(cx, |store, cx| store.create_cut(Some(name), Some(timeline), cx));
                    }))
                    .into_any_element(),
            );

            let name = edit.name.clone();

            rows.push(
                action("cut-rename", "edit", t("agent.editing.renameCut"), p)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.renaming = true;
                        let value = name.clone();
                        this.name_input.update(cx, |input, cx| {
                            input.set_value(value, window, cx);
                            input.focus(window, cx);
                        });
                        window.dispatch_action(Box::new(gpui_kit::component::input::SelectAll), cx);
                        cx.notify();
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

    fn versions_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let versions = self.versions(cx);
        let selected = self.store.read(cx).editing.version.clone();
        let mut rows: Vec<AnyElement> = Vec::new();

        rows.push(
            menu_row("version-sequence", selected.is_none(), p)
                .child(div().flex_1().min_w_0().truncate().px_1().child(t("agent.editing.sequence")))
                .when(selected.is_none(), |row| row.child(icon("check", 16, p.accent)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.store.update(cx, |store, cx| {
                        store.editing.version = None;
                        cx.notify();
                    });
                }))
                .into_any_element(),
        );

        if !versions.is_empty() {
            rows.push(menu_separator(p).into_any_element());
        }

        for version in &versions {
            let key = version.key.clone();
            let active = selected.as_ref() == Some(&key);
            let name = if version.name.is_empty() { format!("v{}", version.number) } else { version.name.clone() };

            rows.push(
                menu_row(SharedString::from(format!("version-{key}")), active, p)
                    .child(div().w(px(96.)).flex_none().truncate().t_caption().text_color(p.tertiary).child(self.version_label(version, &versions)))
                    .child(div().flex_1().min_w_0().truncate().px_1().child(name))
                    .when(active, |row| row.child(icon("check", 16, p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        let key = key.clone();
                        this.store.update(cx, |store, cx| {
                            store.editing.playing = false;
                            store.editing.version = Some(key);
                            cx.notify();
                        });
                    }))
                    .into_any_element(),
            );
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
    pub(super) fn select_field(&self, id: &str, options: Vec<(String, String)>, current: String, p: Palette, on_pick: impl Fn(&mut EditingStage, &str, &mut Context<EditingStage>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let label = options.iter().find(|(_, value)| *value == current).map(|(label, _)| label.clone()).unwrap_or_default();
        let anchor = format!("select:{id}");
        let on_pick: Rc<dyn Fn(&mut EditingStage, &str, &mut Context<EditingStage>)> = Rc::new(on_pick);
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

    /// 确认框：宽 420，居中，遮罩 `overlay-image`
    pub(super) fn render_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog?;
        let store = self.store.read(cx);
        let edit: Option<Edit> = store.current_edit();
        let layout_duration = self.snapshot(cx).1.duration;
        let quote = store.editing.quote.clone();

        let (title, text, ok, danger) = match dialog {
            Dialog::DeleteCut => (t("agent.editing.deleteCutTitle"), t_with("agent.editing.deleteCutText", &[("name", edit.map(|edit| edit.name).unwrap_or_default())]), t("agent.editing.deleteCut"), true),
            Dialog::Transcribe => {
                let credits = quote.map_or(0, |quote| ((layout_duration / 60.0) * quote.credits_per_minute as f64 - 1e-9).ceil().max(1.0) as i64);

                (
                    t("agent.editing.transcribeTitle"),
                    t_with("agent.editing.transcribeText", &[("seconds", format!("{}", layout_duration.round() as i64)), ("credits", credits.to_string())]),
                    t_with("agent.editing.transcribeConfirm", &[("credits", credits.to_string())]),
                    false,
                )
            }
        };

        let confirm = div()
            .id("dialog-ok")
            .h_flex()
            .h(px(36.))
            .px_4()
            .items_center()
            .justify_center()
            .rounded_full()
            .t_body_strong()
            .text_color(p.inverse)
            .bg(if danger { p.warning } else { p.primary })
            .cursor_pointer()
            .child(ok)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.dialog = None;

                match dialog {
                    Dialog::DeleteCut => this.store.update(cx, |store, cx| store.delete_cut(cx)),
                    Dialog::Transcribe => this.store.update(cx, |store, cx| store.transcribe(cx)),
                }

                cx.notify();
            }));

        let cancel = div()
            .id("dialog-cancel")
            .h_flex()
            .h(px(36.))
            .px_4()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(p.surface)
            .t_body()
            .text_color(p.primary)
            .shadow(vec![inset_ring(p.border)])
            .cursor_pointer()
            .child(t("common.cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.dialog = None;
                cx.notify();
            }));

        Some(
            deferred(
                div()
                    .id("dialog-scrim")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(p.overlay_image)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dialog = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("dialog-panel")
                            .v_flex()
                            .w(px(420.))
                            .max_w_full()
                            .p(px(32.))
                            .rounded(px(20.))
                            .bg(p.surface)
                            .shadow(p.dialog())
                            .text_color(p.primary)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(div().t_title().child(title))
                            .child(div().mt_3().t_body().text_color(p.secondary).child(text))
                            .child(div().mt_8().h_flex().justify_end().gap_2().child(cancel).child(confirm)),
                    ),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }

    /// 提示条：底部居中
    pub(super) fn render_notice(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.store.read(cx).editing.notice.clone()?;

        Some(
            deferred(
                div().absolute().bottom(px(24.)).left_0().right_0().flex().justify_center().child(
                    div()
                        .h_flex()
                        .max_w(px(480.))
                        .gap_2()
                        .px_4()
                        .py(px(10.))
                        .items_center()
                        .rounded_full()
                        .bg(p.primary)
                        .text_color(p.inverse)
                        .t_body()
                        .when(!notice.ok, |toast| toast.child(icon("info", 16, p.inverse)))
                        .child(notice.text),
                ),
            )
            .with_priority(30)
            .into_any_element(),
        )
    }
}
