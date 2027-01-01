//! 首页的输入框：一行文字，左侧添加文件，右侧为技能、模型、风格与发送，内容多时向下增高；文件、技能与风格显示在文字上方；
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
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::popup::{Align, BoundsCell, Place, Side, popup};
use crate::ui::{icon, tooltip};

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
    skills_open: bool,
    skills_cell: BoundsCell,
    opener: OpenProject,
}

impl StartComposer {
    pub fn new(store: Entity<AppStore>, opener: OpenProject, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8));
        let models = cx.new(|cx| ModelMenu::new(store.clone(), window, cx));
        let panel = cx.weak_entity();
        store.update(cx, |store, _| store.watch_agent_draft(panel, Self::unsent));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
            InputEvent::Change => {
                // 空白时输入「/」打开技能菜单
                if this.editor.read(cx).value().as_ref() == "/" && !this.store.read(cx).start.skills.is_empty() {
                    this.editor.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                    this.skills_open = true;
                }
                cx.notify();
            }
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
            InputEvent::PressEnter { .. } => {}
        })
        .detach();
        cx.subscribe(&models, |this, _, Changed(picked): &Changed, cx| {
            this.picked = picked.clone();
            cx.notify();
        })
        .detach();

        Self {
            store,
            editor,
            files: Vec::new(),
            skill: None,
            style: None,
            models,
            picked: Picked::default(),
            style_dialog: None,
            skills_open: false,
            skills_cell: BoundsCell::default(),
            opener,
        }
    }

    /// 导入文件并让输入框取得焦点
    pub fn import(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.add_files(paths, cx);
        self.editor.update(cx, |state, cx| state.focus(window, cx));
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

    pub fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.import(paths, window, cx));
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

    /// 已选的技能、风格与文件
    fn chips(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let skill = self.skill.as_ref().and_then(|key| self.store.read(cx).start.skills.iter().find(|item| &item.key == key)).cloned();
        let mut chips = Vec::new();

        if let Some(skill) = skill {
            chips.push(chip(
                "skill-remove".into(),
                Some("skill"),
                skill.name,
                true,
                p,
                cx.listener(|this, _, _, cx| {
                    this.skill = None;
                    cx.notify();
                }),
            ));
        }
        if let Some(style) = &self.style {
            chips.push(chip(
                "style-remove".into(),
                Some("palette"),
                style.name.clone(),
                true,
                p,
                cx.listener(|this, _, _, cx| {
                    this.style = None;
                    cx.notify();
                }),
            ));
        }
        for (index, path) in self.files.iter().enumerate() {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let glyph = match file_kind(path).map(|(kind, _, _)| kind) {
                Some("image") => "type-image",
                Some("video") => "type-video",
                Some("audio") => "music",
                _ => "agent-script",
            };
            let remove = path.clone();

            chips.push(chip(
                SharedString::from(format!("file-remove-{index}")),
                Some(glyph),
                name,
                false,
                p,
                cx.listener(move |this, _, _, cx| {
                    this.files.retain(|path| *path != remove);
                    cx.notify();
                }),
            ));
        }

        chips
    }

    fn skills_popup(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let skills = self.store.read(cx).start.skills.clone();
        let (pick, close) = (cx.weak_entity(), cx.weak_entity());
        let menu = crate::chat::widgets::skill_menu(&skills, self.skill.as_deref(), p, move |skill, window, cx| {
            let _ = pick.update(cx, |this, cx| {
                this.skill = skill;
                this.skills_open = false;
                this.editor.update(cx, |state, cx| state.focus(window, cx));
                cx.notify();
            });
        });

        popup(window, cx, self.skills_cell.get(), Place::new(Side::Below, Align::End, 8.), menu, move |window, cx| {
            let _ = close.update(cx, |this, cx| {
                this.skills_open = false;
                this.editor.update(cx, |state, cx| state.focus(window, cx));
                cx.notify();
            });
        })
    }
}

/// 输入框里的图标按钮：36 见方、圆角 10
pub(super) fn tool(id: &'static str, glyph: &'static str, label: String, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .when(active, |button| button.bg(p.alpha1))
        .hover(|button| button.bg(p.alpha1))
        .active(|button| button.bg(p.alpha2))
        .when(!active, |button| button.tooltip(tooltip::text(label)))
        .child(icon(glyph, 20, p.secondary))
}

/// 已选内容：图标、名称与移除按钮；`accent` 为强调色，否则为中性色
fn chip(
    id: SharedString,
    glyph: Option<&'static str>,
    name: String,
    accent: bool,
    p: Palette,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (fill, color) = if accent { (p.accent.opacity(0.1), p.accent) } else { (p.alpha2, p.primary) };

    div()
        .h(px(28.))
        .max_w(px(240.))
        .h_flex()
        .items_center()
        .gap(px(6.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(8.))
        .bg(fill)
        .t_caption()
        .text_color(color)
        .children(glyph.map(|glyph| icon(glyph, 16, if accent { p.accent } else { p.secondary })))
        .child(div().min_w_0().truncate().child(name.clone()))
        .child(
            div()
                .id(id)
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|button| button.bg(p.alpha2))
                .tooltip(tooltip::text(t_with("agent.composer.remove", &[("name", name)])))
                .child(icon("close", 12, color))
                .on_click(on_remove),
        )
        .into_any_element()
}

/// 空白时的提示；有技能可用时提到 `/`，画成键帽
fn prompt(p: Palette, skills: bool) -> impl IntoElement {
    let text = if skills { t_with("desktop.home.prompt", &[("key", "\u{0}".to_owned())]) } else { t("desktop.home.promptPlain") };
    let (before, after) = text.split_once('\u{0}').map_or((text.clone(), String::new()), |(a, b)| (a.to_owned(), b.to_owned()));

    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .h_flex()
        .items_center()
        .gap(px(6.))
        .t_body()
        .text_color(if p.dark { p.tertiary } else { p.disabled })
        .whitespace_nowrap()
        .child(div().flex_none().child(before.trim_end().to_owned()))
        .when(skills, |line| {
            line.child(
                div()
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.panel_border())
                    .bg(p.panel())
                    .t_caption()
                    .text_color(p.secondary)
                    .child("/"),
            )
        })
        .child(div().flex_none().child(after.trim_start().to_owned()))
}

impl Render for StartComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (sending, has_skills) = {
            let store = self.store.read(cx);
            (store.start.sending, !store.start.skills.is_empty())
        };
        let ready = self.ready(cx);
        let empty = self.editor.read(cx).value().is_empty();
        let focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let chips = self.chips(p, cx);
        let skills = self.skills_open.then(|| self.skills_popup(p, window, cx));
        let armed = element_tween(window, cx, "send-armed", if ready { 1. } else { 0. }, 160, cubic_out);

        let send = div()
            .id("start-send")
            .relative()
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(p.disabled)
            .child(div().absolute().inset_0().rounded(px(10.)).bg(p.accent).opacity(armed))
            .child(div().relative().child(icon("arrow-up", 20, p.on_image)))
            .when(ready, |button| {
                button
                    .cursor_pointer()
                    .hover(|button| button.opacity(0.9))
                    .active(|button| button.opacity(0.8))
                    .tooltip(tooltip::keyed(t("agent.composer.send"), if cfg!(target_os = "macos") { "⌘↩" } else { "Ctrl ↩" }))
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
            });

        div()
            .id("start-composer")
            .relative()
            .v_flex()
            .w_full()
            .px(px(7.))
            .py(px(7.))
            .rounded(px(12.))
            .bg(p.well())
            .border_1()
            .border_color(if focused { p.accent.opacity(0.7) } else { p.panel_border() })
            .when(!focused, |composer| composer.hover(|composer| composer.border_color(p.border_strong)))
            .drag_over::<ExternalPaths>(move |composer, _, _, _| composer.border_color(p.accent).bg(p.accent.opacity(0.08)))
            .when(sending, |composer| composer.opacity(0.6))
            .when(!chips.is_empty(), |composer| {
                composer.child(div().h_flex().flex_wrap().gap(px(6.)).px(px(3.)).pt(px(3.)).pb(px(7.)).children(chips))
            })
            .child(
                div()
                    .h_flex()
                    .min_w_0()
                    .items_end()
                    .gap(px(4.))
                    .child(
                        tool("start-attach", "plus", t("agent.composer.attach"), false, p)
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .mx(px(4.))
                            .child(div().mx(px(-10.)).child(Textarea::new(&self.editor).appearance(false).bordered(false)))
                            .when(empty, |field| field.child(prompt(p, has_skills))),
                    )
                    .when(has_skills, |row| {
                        row.child(
                            tool("start-skills", "skill", t("agent.start.skills"), self.skills_open, p)
                                .child(self.skills_cell.track())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.skills_open = !this.skills_open;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(self.models.clone())
                    .child(
                        tool("style-button", "palette", t("agent.styles.title"), self.style_dialog.is_some(), p)
                            .on_click(cx.listener(|this, _, window, cx| this.open_styles(window, cx))),
                    )
                    .child(div().ml(px(4.)).child(send)),
            )
            .children(skills)
            .children(self.style_dialog.clone().map(|dialog| div().child(dialog)))
            .when(sending, |composer| composer.occlude())
    }
}
