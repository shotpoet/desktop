//! 对话栏顶行：项目名菜单、新建对话、对话切换菜单与就地改名

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Escape, Input, InputEvent};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{
    ChatEvent, ChatPanel, Confirm, Popup, ProjectAction, Rename, RenameTarget, Snap, session_title,
    time::ago,
    widgets::{Tip, menu_item, menu_separator, popup, spinner},
};
use crate::{
    i18n::t,
    store::chat::failure_text,
    theme::{Palette, Typography},
    ui::icon,
};

impl ChatPanel {
    pub(super) fn render_header(&self, snap: &Snap, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let renaming_project = self.rename.as_ref().is_some_and(|rename| matches!(rename.target, RenameTarget::Project));
        let renaming_session = self.rename.as_ref().is_some_and(|rename| matches!(rename.target, RenameTarget::Session(_)));
        let project_open = matches!(self.popup, Some((Popup::Project, _)));
        let sessions_open = matches!(self.popup, Some((Popup::Sessions, _)));

        let project: AnyElement = if renaming_project {
            self.rename_input(p, 0.).into_any_element()
        } else {
            div()
                .id("project-name")
                .h(px(36.))
                .min_w_0()
                .max_w_full()
                .flex()
                .items_center()
                .px(px(8.))
                .rounded_full()
                .t_body_strong()
                .text_color(p.primary)
                .cursor_pointer()
                .hover(|s| s.bg(p.surface_hover))
                .when(project_open, |s| s.bg(p.surface_hover))
                .gap(px(6.))
                .child(crate::pages::projects::Kind::Agent.badge(p))
                .child(div().truncate().child(snap.project_name.clone()))
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    let at = event.position();

                    this.open_popup(Popup::Project, point(this.origin.get().x + px(12.), at.y.max(px(48.)) + px(4.)), cx);
                }))
                .into_any_element()
        };

        let controls: AnyElement = if renaming_session {
            div().flex_none().child(self.rename_input(p, 160.)).into_any_element()
        } else {
            div()
                .h_flex()
                .h(px(36.))
                .flex_none()
                .items_center()
                .child(
                    div()
                        .id("new-session")
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .group("new-session")
                        .child(icon("chat-plus", 20, p.secondary))
                        .hover(|s| s.opacity(0.7))
                        .tip(t("agent.chat.newSession"))
                        .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.create_session(cx)))),
                )
                .child(
                    div()
                        .id("sessions")
                        .ml(px(-4.))
                        .w(px(24.))
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .child(icon("chevron-down", 16, if sessions_open { p.primary } else { p.tertiary }))
                        .hover(|s| s.opacity(0.7))
                        .tip(t("agent.chat.sessions"))
                        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                            let at = event.position();

                            this.open_popup(Popup::Sessions, point(at.x + px(12.), px(52.)), cx);
                        })),
                )
                .into_any_element()
        };

        div()
            .h(px(52.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .bg(p.surface)
            .window_control_area(WindowControlArea::Drag)
            .children(crate::workspace::chrome::window_start(cx))
            .child(div().flex_1().min_w_0().h_flex().child(project))
            .child(controls)
    }

    /// 就地改名的输入框：打开即选中全部文字，回车或失焦保存，Esc 取消
    fn rename_input(&self, p: Palette, width: f32) -> impl IntoElement {
        let Some(rename) = self.rename.as_ref() else { return div().into_any_element() };

        div()
            .h(px(36.))
            .when(width > 0., |s| s.w(px(width)))
            .when(width == 0., |s| s.w_full())
            .min_w_0()
            .flex()
            .items_center()
            .px(px(8.))
            .rounded(px(12.))
            .bg(p.surface)
            .border_1()
            .border_color(p.accent)
            .t_body_strong()
            .text_color(p.primary)
            .child(Input::new(&rename.input).appearance(false).bordered(false).focus_bordered(false))
            .into_any_element()
    }

    pub(super) fn start_rename(&mut self, target: RenameTarget, window: &mut Window, cx: &mut Context<Self>) {
        let current = match &target {
            RenameTarget::Project => self.store.read(cx).board.as_ref().map(|board| board.project.name.clone()).unwrap_or_default(),
            RenameTarget::Session(key) => self
                .store
                .read(cx)
                .sessions
                .iter()
                .find(|session| &session.key == key)
                .map(|session| session.title.clone())
                .unwrap_or_default(),
        };
        let input = self.text_input(&current, "", window, cx);

        self.subscribe_input(&input, window, cx, |this, event, _, cx| match event {
            InputEvent::PressEnter { .. } => this.save_rename(true, cx),
            InputEvent::Blur => this.save_rename(false, cx),
            _ => {}
        });

        // 选中全部文字
        input.update(cx, |input, cx| input.select_all(window, cx));

        self.rename = Some(Rename { target, input, settled: false });
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(rename) = self.rename.as_mut() {
            rename.settled = true;
        }
        self.rename = None;
        cx.notify();
    }

    fn save_rename(&mut self, _keep: bool, cx: &mut Context<Self>) {
        let Some(rename) = self.rename.as_mut().filter(|rename| !rename.settled) else { return };

        rename.settled = true;

        let value = rename.input.read(cx).value().trim().to_owned();
        let target = match &rename.target {
            RenameTarget::Project => RenameTarget::Project,
            RenameTarget::Session(key) => RenameTarget::Session(key.clone()),
        };

        self.rename = None;
        cx.notify();

        match target {
            RenameTarget::Session(key) => self.store.update(cx, |store, cx| store.rename_session(&key, &value, cx)),
            RenameTarget::Project => self.rename_project(value, cx),
        }
    }

    fn rename_project(&mut self, name: String, cx: &mut Context<Self>) {
        let (Some(project), Some(current)) =
            (self.store.read(cx).project.clone(), self.store.read(cx).board.as_ref().map(|board| board.project.name.clone()))
        else {
            return;
        };

        if name.is_empty() || name == current {
            return;
        }

        let client = self.store.read(cx).client.clone();

        cx.spawn(async move |this, cx| {
            let patch = shotpoet_core::agent::ProjectPatch { name: Some(name.clone()), ..Default::default() };
            let result = shotpoet_core::spawn(async move { client.update_project(&project, &patch).await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(next)) => this.store.update(cx, |store, cx| {
                    if let Some(board) = store.board.as_mut() {
                        board.project.name = next.name.clone();
                    }
                    if let Some(item) = store.projects.iter_mut().find(|item| item.key == next.key) {
                        item.name = next.name;
                    }
                    cx.notify();
                }),
                Ok(Err(error)) => {
                    this.store.update(cx, |store, cx| store.chat_toast(failure_text(&error, &t("agent.projects.renameFailed")), false, cx))
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    pub(super) fn delete_project(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.store.read(cx).project.clone() else { return };
        let client = self.store.read(cx).client.clone();

        cx.spawn(async move |this, cx| {
            let target = project.clone();
            let result = shotpoet_core::spawn(async move { client.delete_project(&target).await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(())) => {
                    this.store.update(cx, |store, cx| {
                        store.projects.retain(|item| item.key != project);
                        cx.notify();
                    });
                    cx.emit(ChatEvent::Project(ProjectAction::Deleted));
                }
                Ok(Err(error)) => {
                    this.store.update(cx, |store, cx| store.chat_toast(failure_text(&error, &t("agent.projects.deleteFailed")), false, cx))
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    /// 项目名菜单：重命名、项目设置、偏好记忆、导出、全部项目、删除项目
    pub(super) fn project_menu(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let action =
            |id: &'static str, name: &'static str, label: String, run: fn(&mut ChatPanel, &mut Window, &mut Context<ChatPanel>)| {
                menu_item(id, Some(name), label, p).on_click(cx.listener(move |this, _, window, cx| {
                    this.close_popup(cx);
                    run(this, window, cx);
                }))
            };

        popup(p)
            .w(px(224.))
            .child(action("menu-rename", "edit", t("agent.workspace.rename"), |this, window, cx| {
                this.start_rename(RenameTarget::Project, window, cx)
            }))
            .child(action("menu-settings", "sliders", t("agent.workspace.settings"), |_, _, cx| {
                cx.emit(ChatEvent::Project(ProjectAction::Settings))
            }))
            .child(action("menu-preferences", "brain", t("agent.preferences.title"), |_, _, cx| {
                cx.emit(ChatEvent::Project(ProjectAction::Preferences))
            }))
            .child(action("menu-export", "download", t("agent.workspace.export"), |_, _, cx| {
                cx.emit(ChatEvent::Project(ProjectAction::Export))
            }))
            .child(action("menu-all", "nav-agent", t("agent.workspace.allProjects"), |_, _, cx| {
                cx.emit(ChatEvent::Project(ProjectAction::AllProjects))
            }))
            .child(menu_separator(p))
            .child(action("menu-delete", "delete", t("agent.workspace.deleteProject"), |this, _, cx| {
                this.confirm = Some(Confirm::DeleteProject);
                cx.notify();
            }))
    }

    /// 对话单选：当前项打勾；运行中的带转圈，等待中的带 `accent` 圆点，空闲的为最近更新时间；其后为新建、重命名与删除
    pub(super) fn sessions_menu(&self, snap: &Snap, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let current = snap.session.as_ref().map(|session| session.key.clone());
        let has = current.is_some();

        popup(p)
            .w(px(256.))
            .max_h(px(480.))
            .when(!snap.sessions.is_empty(), |menu| {
                menu.child(div().id("sessions-list").v_flex().overflow_y_scroll().children(snap.sessions.iter().map(|session| {
                    let key = session.key.clone();
                    let selected = current.as_deref() == Some(session.key.as_str());

                    menu_item(SharedString::from(format!("session-{}", session.key)), None, session_title(session), p)
                        .when(selected, |item| item.bg(p.surface_hover))
                        .child(match session.status.as_str() {
                            "idle" => {
                                div().flex_none().t_caption().text_color(p.tertiary).child(ago(&session.updated_at)).into_any_element()
                            }
                            "running" => {
                                spinner(SharedString::from(format!("session-spin-{}", session.key)), 14., p.accent).into_any_element()
                            }
                            _ => div().size(px(6.)).flex_none().rounded_full().bg(p.accent).into_any_element(),
                        })
                        .child(div().size(px(16.)).flex_none().when(selected, |s| s.child(icon("check", 16, p.accent))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_popup(cx);
                            this.store.update(cx, |store, cx| store.select_session(&key, cx));
                        }))
                })))
                .child(menu_separator(p))
            })
            .child(menu_item("menu-new-session", Some("chat-plus"), t("agent.chat.newSession"), p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.close_popup(cx);
                    this.store.update(cx, |store, cx| store.create_session(cx));
                },
            )))
            .child(
                menu_item("menu-rename-session", Some("edit"), t("agent.chat.renameSession"), p)
                    .when(!has, |item| item.opacity(0.5))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let Some(key) = this.store.read(cx).session.as_ref().map(|session| session.key.clone()) else { return };

                        this.close_popup(cx);
                        this.start_rename(RenameTarget::Session(key), window, cx);
                    })),
            )
            .child(
                menu_item("menu-delete-session", Some("delete"), t("agent.chat.delete"), p).when(!has, |item| item.opacity(0.5)).on_click(
                    cx.listener(|this, _, _, cx| {
                        let Some(key) = this.store.read(cx).session.as_ref().map(|session| session.key.clone()) else { return };

                        this.close_popup(cx);
                        this.confirm = Some(Confirm::DeleteSession(key));
                        cx.notify();
                    }),
                ),
            )
    }
}

/// 改名输入框里的 Esc 取消
pub(super) fn escape_cancel(this: &mut ChatPanel, _: &Escape, _: &mut Window, cx: &mut Context<ChatPanel>) {
    if this.rename.is_some() {
        this.cancel_rename(cx);
    }
}
