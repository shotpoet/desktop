//! 对话栏顶行的项目名：点击打开菜单（重命名、项目设置、偏好、导出、全部项目、删除项目）；重命名就地进行；
//! 对话栏的标题栏把它放在左侧，`on_export` 打开导出中心

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, SelectAll};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::dialogs::{ConfirmDialog, Confirmed, PreferencesDialog, SettingsDialog};
use super::nav;
use super::widgets::{backdrop, dropdown, menu_item, menu_separator, popup};
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};

enum Dialog {
    Settings(Entity<SettingsDialog>),
    Preferences(Entity<PreferencesDialog>),
    Delete(Entity<ConfirmDialog>),
}

pub struct ProjectMenu {
    store: Entity<AppStore>,
    open: bool,
    renaming: Option<Entity<InputState>>,
    saving: bool,
    dialog: Option<Dialog>,
    on_export: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl ProjectMenu {
    pub fn new(store: Entity<AppStore>, on_export: impl Fn(&mut Window, &mut App) + 'static, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store, open: false, renaming: None, saving: false, dialog: None, on_export: Rc::new(on_export) }
    }

    fn name(&self, cx: &App) -> String {
        self.store.read(cx).current_project().map(|project| project.name.clone()).unwrap_or_default()
    }

    fn key(&self, cx: &App) -> Option<String> {
        self.store.read(cx).project.clone()
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name(cx);
        let state = cx.new(|cx| InputState::new(window, cx).default_value(name));

        cx.subscribe_in(&state, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.save_name(true, window, cx),
            InputEvent::Blur => this.save_name(false, window, cx),
            _ => {}
        })
        .detach();
        state.update(cx, |state, cx| state.focus(window, cx));
        window.dispatch_action(SelectAll.boxed_clone(), cx);
        self.renaming = Some(state);
        self.open = false;
        cx.notify();
    }

    /// 回车或失焦保存：名称为空或没有变化时直接收起；回车保存失败时留在输入框
    fn save_name(&mut self, keep: bool, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(state), Some(key)) = (self.renaming.clone(), self.key(cx)) else { return };
        if self.saving {
            return;
        }

        let name = state.read(cx).value().trim().to_owned();
        if name.is_empty() || name == self.name(cx) {
            self.renaming = None;
            cx.notify();
            return;
        }

        self.saving = true;
        let entity = cx.entity();

        self.store.update(cx, |store, cx| {
            store.rename_project(&key, name, move |ok, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.saving = false;
                    if ok || !keep {
                        this.renaming = None;
                    }
                    cx.notify();
                });
            }, cx)
        });
        cx.notify();
    }

    fn open_dialog(&mut self, dialog: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;

        match dialog {
            "settings" => {
                let view = cx.new(|cx| SettingsDialog::new(self.store.clone(), None, window, cx));
                cx.subscribe(&view, |this, _, _: &DismissEvent, cx| {
                    this.dialog = None;
                    cx.notify();
                })
                .detach();
                self.dialog = Some(Dialog::Settings(view));
            }
            "preferences" => {
                let view = cx.new(|cx| PreferencesDialog::new(self.store.clone(), window, cx));
                cx.subscribe(&view, |this, _, _: &DismissEvent, cx| {
                    this.dialog = None;
                    cx.notify();
                })
                .detach();
                self.dialog = Some(Dialog::Preferences(view));
            }
            _ => {
                let name = self.name(cx);
                let view = cx.new(|cx| ConfirmDialog::new(t("agent.workspace.deleteProject"), t_with("agent.workspace.deleteText", &[("name", name)]), t("common.delete"), true, window, cx));
                cx.subscribe(&view, |this, _, event: &Confirmed, cx| {
                    this.dialog = None;
                    if event.0 {
                        this.remove(cx);
                    }
                    cx.notify();
                })
                .detach();
                self.dialog = Some(Dialog::Delete(view));
            }
        }
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key(cx) else { return };

        self.store.update(cx, |store, cx| {
            store.delete_project(&key, |ok, cx| {
                if ok {
                    nav::go_projects(cx);
                }
            }, cx)
        });
    }
}

impl Render for ProjectMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let name = self.name(cx);
        let export = self.on_export.clone();

        let head = match &self.renaming {
            Some(state) => div()
                .h(px(36.))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .px(px(8.))
                .rounded(px(12.))
                .bg(p.surface)
                .border_1()
                .border_color(p.accent)
                .t_body_strong()
                .when(self.saving, |input| input.opacity(0.6))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" && !this.saving {
                        cx.stop_propagation();
                        this.renaming = None;
                        cx.notify();
                    }
                }))
                .child(div().mx(px(-10.)).flex_1().child(Input::new(state).appearance(false).bordered(false).aria_label(t("agent.projects.name"))))
                .into_any_element(),
            None => div()
                .relative()
                .min_w_0()
                .max_w_full()
                .child(
                    div()
                        .id("project-menu")
                        .h(px(36.))
                        .min_w_0()
                        .max_w_full()
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .rounded_full()
                        .t_body_strong()
                        .cursor_pointer()
                        .when(self.open, |button| button.bg(p.surface_hover))
                        .hover(|button| button.bg(p.surface_hover))
                        .child(div().min_w_0().truncate().child(name))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open = !this.open;
                            cx.notify();
                        })),
                )
                .when(self.open, |holder| {
                    let entity = cx.entity();

                    holder
                        .child(backdrop(window, "project-menu-backdrop", move |_, cx| {
                            entity.update(cx, |this, cx| {
                                this.open = false;
                                cx.notify();
                            })
                        }))
                        .child(dropdown(
                            false,
                            false,
                            4.,
                            popup(p, 224.)
                                .child(menu_item("pm-rename", p, "edit", t("agent.workspace.rename")).on_click(cx.listener(|this, _, window, cx| this.start_rename(window, cx))))
                                .child(menu_item("pm-settings", p, "sliders", t("agent.workspace.settings")).on_click(cx.listener(|this, _, window, cx| this.open_dialog("settings", window, cx))))
                                .child(menu_item("pm-preferences", p, "brain", t("agent.preferences.title")).on_click(cx.listener(|this, _, window, cx| this.open_dialog("preferences", window, cx))))
                                .child(menu_item("pm-export", p, "download", t("agent.workspace.export")).on_click(cx.listener(move |this, _, window, cx| {
                                    this.open = false;
                                    cx.notify();
                                    export(window, cx);
                                })))
                                .child(menu_item("pm-all", p, "nav-agent", t("agent.workspace.allProjects")).on_click(cx.listener(|this, _, _, cx| {
                                    this.open = false;
                                    cx.notify();
                                    nav::go_projects(cx);
                                })))
                                .child(menu_separator(p))
                                .child(menu_item("pm-delete", p, "delete", t("agent.workspace.deleteProject")).on_click(cx.listener(|this, _, window, cx| this.open_dialog("delete", window, cx)))),
                        ))
                })
                .into_any_element(),
        };

        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(head)
            .children(self.dialog.as_ref().map(|dialog| match dialog {
                Dialog::Settings(view) => div().child(view.clone()),
                Dialog::Preferences(view) => div().child(view.clone()),
                Dialog::Delete(view) => div().child(view.clone()),
            }))
    }
}
