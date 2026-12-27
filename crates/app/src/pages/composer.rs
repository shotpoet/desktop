//! 起始页的大输入框：宽 768、圆角 24；文字区在上，其下为工具栏（添加文件、模型、风格与发送）；
//! 发送时新建项目（名称取第一行文字），按所选模型与风格写入项目设置，新建对话并发出这条消息，随后进入工作台

use std::path::PathBuf;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::AgentStyle;

use super::models::{Changed, ModelMenu, Picked};
use super::nav::OpenProject;
use super::styles::{StyleDialog, StylePicked};
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::store::start::{StartInput, file_kind};
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;

/// 本机文件合计不超过 40 MB，与后端一致
const MAX_TOTAL: u64 = 40 << 20;
const TEXT_LIMIT: u64 = 1 << 20;

pub struct StartComposer {
    store: Entity<AppStore>,
    editor: Entity<TextareaState>,
    files: Vec<PathBuf>,
    skill: Option<String>,
    style: Option<AgentStyle>,
    models: Entity<ModelMenu>,
    picked: Picked,
    style_dialog: Option<Entity<StyleDialog>>,
    opener: OpenProject,
}

impl StartComposer {
    pub fn new(store: Entity<AppStore>, opener: OpenProject, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 10).placeholder(t("agent.start.placeholder")));
        let models = cx.new(|cx| ModelMenu::new(store.clone(), window, cx));
        let panel = cx.weak_entity();
        store.update(cx, |store, _| store.watch_agent_draft(panel, Self::unsent));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        cx.subscribe(&models, |this, _, Changed(picked): &Changed, cx| {
            this.picked = picked.clone();
            cx.notify();
        })
        .detach();

        Self { store, editor, files: Vec::new(), skill: None, style: None, models, picked: Picked::default(), style_dialog: None, opener }
    }

    /// 选用技能并让输入框取得焦点
    pub fn pick_skill(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.skill = Some(key.to_owned());
        self.editor.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().trim().to_owned()
    }

    fn unsent(&self, cx: &App) -> bool {
        !self.editor.read(cx).value().trim().is_empty() || !self.files.is_empty() || self.skill.is_some()
    }

    fn ready(&self, cx: &App) -> bool {
        let store = self.store.read(cx);
        self.unsent(cx) && !store.start.sending && !store.start.creating
    }

    /// 添加本机文件：格式与大小不合要求的提示原因
    fn add_files(&mut self, picked: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut total: u64 = self.files.iter().filter_map(|path| std::fs::metadata(path).ok()).map(|meta| meta.len()).sum();
        let mut texts: u64 = self
            .files
            .iter()
            .filter(|path| file_kind(path).is_some_and(|(kind, _, _)| kind == "text"))
            .filter_map(|path| std::fs::metadata(path).ok())
            .map(|meta| meta.len())
            .sum();

        for path in picked {
            let Some((kind, _, limit)) = file_kind(&path) else {
                self.store.update(cx, |store, cx| store.toast(t("agent.composer.unsupported"), cx));
                continue;
            };
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);

            if size > limit || total + size > MAX_TOTAL || (kind == "text" && texts + size > TEXT_LIMIT) {
                let cap = if total + size > MAX_TOTAL { MAX_TOTAL } else { limit };
                self.store.update(cx, |store, cx| store.toast(t_with("agent.composer.tooLarge", &[("size", (cap >> 20).to_string())]), cx));
                continue;
            }

            total += size;
            if kind == "text" {
                texts += size;
            }
            if !self.files.contains(&path) {
                self.files.push(path);
            }
        }

        cx.notify();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| this.add_files(paths, cx));
        })
        .detach();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) || self.store.read(cx).agent_exit_pending() {
            return;
        }

        let skill_name = self
            .skill
            .as_ref()
            .and_then(|key| self.store.read(cx).start.skills.iter().find(|skill| &skill.key == key).map(|skill| skill.name.clone()))
            .unwrap_or_default();
        let input = StartInput {
            text: self.text(cx),
            skill: self.skill.clone().unwrap_or_default(),
            style: self.style.as_ref().map(|style| style.key.clone()).unwrap_or_default(),
            image_model: self.picked.image.clone(),
            video_model: self.picked.video.clone(),
            files: self.files.clone(),
        };
        let opener = self.opener.clone();
        let navigation = self.store.read(cx).start.navigation;
        let sent = (self.editor.read(cx).value().to_string(), self.files.clone(), self.skill.clone());
        let entity = cx.weak_entity();
        let handle = window.window_handle();

        self.store.update(cx, |store, cx| {
            store.start_project(
                input,
                skill_name,
                move |key, cx| {
                    let Some(entity) = entity.upgrade() else { return };
                    // 仅清除提交时的内容，保留用户等待期间的新输入
                    let _ = handle.update(cx, |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            if this.editor.read(cx).value().as_ref() == sent.0.as_str() && !this.editor.read(cx).is_composing() {
                                this.editor.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                            }
                            this.files.retain(|file| !sent.1.contains(file));
                            if this.skill == sent.2 {
                                this.skill = None;
                            }
                            cx.notify();
                        });
                    });
                    if entity.read(cx).store.read(cx).start.navigation == navigation {
                        opener(key, cx);
                    }
                },
                cx,
            )
        });
    }

    fn open_styles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let value = self.style.as_ref().map(|style| style.key.clone());
        let dialog = cx.new(|cx| StyleDialog::new(store, value, window, cx));

        cx.subscribe(&dialog, |this, _, StylePicked(style): &StylePicked, cx| {
            this.style = Some(style.clone());
            cx.notify();
        })
        .detach();
        cx.subscribe(&dialog, |this, _, _: &DismissEvent, cx| {
            this.style_dialog = None;
            cx.notify();
        })
        .detach();
        self.style_dialog = Some(dialog);
        cx.notify();
    }

    /// 文字工具按钮：高 36、左 8 右 12、20 的图标与文字
    fn text_tool(&self, id: &'static str, p: crate::theme::Palette, name: &str, label: String) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(36.))
            .min_w_0()
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .pl(px(8.))
            .pr(px(12.))
            .rounded_full()
            .t_body()
            .text_color(p.primary)
            .cursor_pointer()
            .hover(|b| b.bg(p.surface_hover))
            .child(icon(name, 20, p.primary))
            .child(label)
    }
}

impl Render for StartComposer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (sending, skills) = {
            let store = self.store.read(cx);
            (store.start.sending, store.start.skills.clone())
        };
        let ready = self.ready(cx);
        let skill = self.skill.as_ref().and_then(|key| skills.iter().find(|item| &item.key == key)).cloned();

        let pill = skill.map(|skill| {
            div().mb(px(8.)).pr(px(8.)).h_flex().child(
                div()
                    .h(px(24.))
                    .max_w_full()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(2.))
                    .pl(px(6.))
                    .rounded_full()
                    .bg(p.accent.opacity(0.08))
                    .t_caption()
                    .text_color(p.accent)
                    .child(icon("skill", 16, p.accent))
                    .child(div().min_w_0().truncate().child(skill.name.clone()))
                    .child(
                        div()
                            .id("skill-remove")
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|b| b.bg(p.accent.opacity(0.16)))
                            .child(icon("close", 12, p.accent))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.skill = None;
                                cx.notify();
                            })),
                    ),
            )
        });

        let chips = (!self.files.is_empty()).then(|| {
            div().mb(px(8.)).pr(px(8.)).h_flex().flex_wrap().gap(px(8.)).children(self.files.iter().enumerate().map(|(index, path)| {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let remove = path.clone();

                div()
                    .h(px(28.))
                    .max_w(px(240.))
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(2.))
                    .pl(px(8.))
                    .rounded_full()
                    .bg(p.surface_hover)
                    .t_caption()
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("file-remove-{index}")))
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|b| b.bg(p.surface_pressed))
                            .tooltip(crate::ui::tooltip::text(t_with("agent.composer.remove", &[("name", name)])))
                            .child(icon("close", 12, p.primary))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.files.retain(|path| *path != remove);
                                cx.notify();
                            })),
                    )
            }))
        });

        let style_tool = match &self.style {
            Some(style) => div()
                .h(px(36.))
                .min_w_0()
                .flex_shrink(1.)
                .h_flex()
                .items_center()
                .rounded_full()
                .bg(p.surface_hover)
                .pr(px(8.))
                .t_body()
                .child(
                    div()
                        .id("style-change")
                        .h_full()
                        .min_w_0()
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .pl(px(8.))
                        .rounded_l_full()
                        .cursor_pointer()
                        .child(icon("palette", 20, p.primary))
                        .child(div().min_w_0().truncate().child(style.name.clone()))
                        .on_click(cx.listener(|this, _, window, cx| this.open_styles(window, cx))),
                )
                .child(
                    div()
                        .id("style-remove")
                        .ml(px(8.))
                        .size(px(20.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|b| b.bg(p.surface_pressed))
                        .child(icon("close", 20, p.primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.style = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            None => self
                .text_tool("style-button", p, "palette", t("agent.styles.title"))
                .on_click(cx.listener(|this, _, window, cx| this.open_styles(window, cx)))
                .into_any_element(),
        };

        let send = div()
            .id("start-send")
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(if ready { p.primary } else { p.disabled })
            .child(icon("arrow-up", 20, if ready { p.inverse } else { p.on_image }))
            .when(ready, |button| button.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.send(window, cx))));

        div()
            .id("start-composer")
            .v_flex()
            .w_full()
            .pt(px(16.))
            .pr(px(8.))
            .pb(px(8.))
            .pl(px(16.))
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.popover())
            .when(sending, |composer| composer.opacity(0.6))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_files(paths.paths().to_vec(), cx)))
            .children(pill)
            .children(chips)
            .child(
                div().pr(px(8.)).child(div().mx(px(-10.)).my(px(-8.)).child(Textarea::new(&self.editor).appearance(false).bordered(false))),
            )
            .child(
                div()
                    .mt(px(24.))
                    .ml(px(-8.))
                    .h_flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("start-attach")
                            .size(px(36.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|b| b.bg(p.surface_hover))
                            .tooltip(crate::ui::tooltip::text(t("agent.composer.attach")))
                            .child(icon("plus", 20, p.primary))
                            .on_click(cx.listener(|this, _, _, cx| this.browse(cx))),
                    )
                    .child(self.models.clone())
                    .child(style_tool)
                    .child(div().flex_1())
                    .child(send),
            )
            .children(self.style_dialog.clone().map(|dialog| div().child(dialog)))
            .when(sending, |composer| composer.occlude())
    }
}
