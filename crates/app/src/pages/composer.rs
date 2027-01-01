//! 首页的输入框：一行文字，左侧添加参考文件，右侧为模型设置与发送，内容多时向下增高；文件叠放在左侧，技能与风格显示在文字上方；
//! 发送时新建项目（名称取第一行文字），按所选模型与风格写入项目设置，新建对话并发出这条消息，随后进入工作台

use std::path::PathBuf;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::AgentStyle;
use shotpoet_core::api::library::MediaKind;

use super::assets::picker::{AssetPicker, AssetsPicked, Chosen};
use super::fan::{self, Fan};
use super::models::{Changed, ModelMenu, Picked};
use super::nav::OpenProject;
use super::styles::{StyleDialog, StylePicked};
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::store::start::{StartInput, file_kind};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView, card, show};
use crate::ui::motion::{cubic_out, element_tween, tween};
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
    asset_dialog: Option<Entity<AssetPicker>>,
    skills_open: bool,
    /// 添加菜单与它的触发按钮
    adding: Option<Entity<MenuView>>,
    add_cell: BoundsCell,
    fan: Fan,
    fan_over: bool,
    /// 展开的参考文件列表
    listing: bool,
    fan_cell: BoundsCell,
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
            asset_dialog: None,
            skills_open: false,
            adding: None,
            add_cell: BoundsCell::default(),
            fan: Fan::default(),
            fan_over: false,
            listing: false,
            fan_cell: BoundsCell::default(),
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
        let picked = self.style.clone();
        let dialog = cx.new(|cx| StyleDialog::new(store, picked, window, cx));

        cx.subscribe(&dialog, |this, _, StylePicked(style): &StylePicked, cx| {
            this.style = style.clone();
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

    fn open_assets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let dialog = cx.new(|cx| AssetPicker::new(store, window, cx));
        cx.subscribe_in(&dialog, window, |this, _, AssetsPicked(chosen): &AssetsPicked, _, cx| this.fetch(chosen, cx)).detach();
        cx.subscribe(&dialog, |this, _, _: &DismissEvent, cx| {
            this.asset_dialog = None;
            cx.notify();
        })
        .detach();
        self.asset_dialog = Some(dialog);
        cx.notify();
    }

    /// 把选中的资产读到本机临时目录，再作为参考文件添加
    fn fetch(&mut self, chosen: &[Chosen], cx: &mut Context<Self>) {
        for asset in chosen {
            let client = self.store.read(cx).client.clone();
            let (name, kind, file) = (asset.name.clone(), asset.kind, asset.file.clone());
            let label = name.clone();
            cx.spawn(async move |this, cx| {
                let saved = shotpoet_core::spawn(async move {
                    let (bytes, mime) = client.bytes(&file).await.ok()?;
                    let kind = mime.as_deref().and_then(extension).or_else(|| sniff(&bytes, kind))?;
                    let folder = std::env::temp_dir().join("shotpoet-references").join(format!("{:x}", hash(&file)));
                    std::fs::create_dir_all(&folder).ok()?;
                    let name: String = name.chars().map(|char| if "/\\:*?\"<>|".contains(char) { '-' } else { char }).take(80).collect();
                    let stem = std::path::Path::new(&name).file_stem()?.to_string_lossy().into_owned();
                    let path = folder.join(format!("{stem}.{kind}"));
                    std::fs::write(&path, bytes).ok()?;
                    Some(path)
                })
                .await
                .ok()
                .flatten();
                let _ = this.update(cx, |this, cx| match saved {
                    Some(path) => this.add_files(vec![path], cx),
                    None => this.store.update(cx, |store, cx| store.toast(t_with("desktop.home.fetchFailed", &[("name", label)]), cx)),
                });
            })
            .detach();
        }
    }

    /// 添加菜单：上传文件、从资产库添加，以及技能与风格
    fn add_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding.take().is_some() {
            return cx.notify();
        }
        let handle = window.window_handle();
        let item = |label: &str, glyph: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>| {
            let page = cx.weak_entity();
            // 菜单先关闭，再打开对话框
            Entry::Item(
                Item::new(t(label), move |_, cx| {
                    let page = page.clone();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| page.update(cx, |this, cx| run(this, window, cx)));
                    });
                })
                .icon(glyph),
            )
        };
        let mut entries = vec![
            item("desktop.home.upload", "upload", |this, window, cx| this.browse(window, cx), cx),
            item("desktop.home.fromAssets", "folder", |this, window, cx| this.open_assets(window, cx), cx),
            Entry::Separator,
        ];
        if !self.store.read(cx).start.skills.is_empty() {
            entries.push(item(
                "desktop.home.pickSkill",
                "skill",
                |this, _, cx| {
                    this.skills_open = true;
                    cx.notify();
                },
                cx,
            ));
        }
        entries.push(item("desktop.home.pickStyle", "palette", |this, window, cx| this.open_styles(window, cx), cx));
        let view = cx.new(|_| MenuView::new(entries, 196.));
        cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.adding = None;
            cx.notify();
        })
        .detach();
        self.adding = Some(view);
        cx.notify();
    }

    /// 读取还没有缩略图的参考文件
    fn read_cards(&mut self, cx: &mut Context<Self>) {
        for (path, slot) in self.fan.missing(&self.files) {
            let file = path.clone();
            let card = cx.background_executor().spawn(async move { fan::render(&file, slot) });
            cx.spawn(async move |this, cx| {
                let card = card.await;
                let _ = this.update(cx, |this, cx| {
                    this.fan.finish((path, slot), card);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// 参考文件列表：逐个移除
    fn file_list(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.files.iter().enumerate().map(|(index, path)| {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let glyph = match file_kind(path).map(|(kind, _, _)| kind) {
                Some("image") => "type-image",
                Some("video") => "type-video",
                Some("audio") => "music",
                _ => "file-text",
            };
            let remove = path.clone();

            div()
                .h(px(36.))
                .flex_none()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .pl(px(8.))
                .pr(px(6.))
                .rounded(px(12.))
                .t_body()
                .hover(|row| row.bg(p.surface_hover))
                .child(icon(glyph, 20, p.primary))
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(
                    div()
                        .id(("file-remove", index))
                        .size(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|button| button.bg(p.alpha2))
                        .tooltip(tooltip::text(t_with("agent.composer.remove", &[("name", name)])))
                        .child(icon("close", 14, p.secondary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.files.retain(|path| *path != remove);
                            this.listing &= !this.files.is_empty();
                            cx.notify();
                        })),
                )
        });
        let list = card(p).w(px(280.)).child(div().id("file-list").v_flex().gap(px(1.)).max_h(px(296.)).overflow_y_scroll().children(rows));
        let close = cx.weak_entity();

        popup(window, cx, self.fan_cell.get(), Place::new(Side::Below, Align::Start, 8.), list, move |_, cx| {
            let _ = close.update(cx, |this, cx| {
                this.listing = false;
                cx.notify();
            });
        })
    }

    /// 已选的技能与风格
    fn chips(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let skill = self.skill.as_ref().and_then(|key| self.store.read(cx).start.skills.iter().find(|item| &item.key == key)).cloned();
        let mut chips = Vec::new();

        if let Some(skill) = skill {
            chips.push(chip(
                "skill-remove".into(),
                Some("skill"),
                skill.name,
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
                p,
                cx.listener(|this, _, _, cx| {
                    this.style = None;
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

        popup(window, cx, self.add_cell.get(), Place::new(Side::Below, Align::Start, 0.).shifted(-4.), menu, move |window, cx| {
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

/// 已选内容：图标、名称与移除按钮
fn chip(
    id: SharedString,
    glyph: Option<&'static str>,
    name: String,
    p: Palette,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (fill, color) = (p.accent.opacity(0.1), p.accent);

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
        .children(glyph.map(|glyph| icon(glyph, 16, color)))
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
                    .size(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.panel_border())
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
        self.read_cards(cx);
        let listing = self.listing.then(|| self.file_list(p, window, cx));
        let adding = self.adding.clone().map(|view| {
            let page = cx.weak_entity();
            show(window, cx, &view, self.add_cell.get(), Place::new(Side::Below, Align::Start, 0.).shifted(-4.), move |_, cx| {
                let _ = page.update(cx, |this, cx| {
                    this.adding = None;
                    cx.notify();
                });
            })
        });
        let filled = !self.files.is_empty();
        let room = tween(window, "reference-room", if filled { 84. } else { 36. }, 320, cubic_out);
        let fan = filled.then(|| {
            let shown = tween(window, "reference-shown", 1., 320, cubic_out);
            div()
                .id("references")
                .absolute()
                .left_0()
                .top(px(-28. + 6. * (1. - shown)))
                .opacity(shown)
                .cursor_pointer()
                .child(self.fan_cell.track())
                .child(self.fan.show(&self.files, self.fan_over || self.listing, window, cx))
                .on_hover(cx.listener(|this, over: &bool, _, cx| {
                    this.fan_over = *over;
                    cx.notify();
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.listing = true;
                    cx.notify();
                }))
        });
        let more = filled.then(|| {
            div()
                .id("start-attach-more")
                .absolute()
                .left(px(48.))
                .top(px(8.))
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.surface_hover)
                .border_1()
                .border_color(p.panel_border())
                .cursor_pointer()
                .hover(|button| button.bg(p.surface_pressed))
                .tooltip(tooltip::text(t("agent.composer.attach")))
                .child(icon("plus", 16, p.secondary))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.add_menu(window, cx);
                }))
        });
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
            .child(div().absolute().inset_0().rounded(px(10.)).bg(p.primary).opacity(armed))
            .child(div().relative().child(icon("arrow-up", 20, if ready { p.inverse } else { p.on_image })))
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
            .border_color(if focused { p.accent } else { p.panel_border() })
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
                        div()
                            .relative()
                            .w(px(room))
                            .h(px(36.))
                            .flex_none()
                            .child(self.add_cell.track())
                            .when(!filled, |slot| {
                                slot.child(
                                    tool("start-attach", "plus", t("agent.composer.attach"), self.adding.is_some(), p)
                                        .on_click(cx.listener(|this, _, window, cx| this.add_menu(window, cx))),
                                )
                            })
                            .children(fan)
                            .children(more),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .mr(px(4.))
                            .child(div().mx(px(-10.)).child(Textarea::new(&self.editor).appearance(false).bordered(false)))
                            .when(empty, |field| field.child(prompt(p, has_skills))),
                    )
                    .child(self.models.clone())
                    .child(send),
            )
            .children(skills)
            .children(adding)
            .children(listing)
            .children(self.asset_dialog.clone().map(|dialog| div().child(dialog)))
            .children(self.style_dialog.clone().map(|dialog| div().child(dialog)))
            .when(sending, |composer| composer.occlude())
    }
}

/// 参考文件支持的扩展名
fn extension(mime: &str) -> Option<&'static str> {
    Some(match mime.split(';').next()?.trim() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        _ => return None,
    })
}

/// 响应没有给出类型时按文件头判断，再退回该类资产的常用格式
fn sniff(bytes: &[u8], kind: MediaKind) -> Option<&'static str> {
    Some(match (bytes, kind) {
        ([0x89, b'P', b'N', b'G', ..], _) => "png",
        ([0xff, 0xd8, ..], _) => "jpg",
        ([b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..], _) => "webp",
        ([b'R', b'I', b'F', b'F', ..], _) => "wav",
        ([b'O', b'g', b'g', b'S', ..], _) => "ogg",
        (_, MediaKind::Video) => "mp4",
        (_, MediaKind::Audio) => "mp3",
        _ => return None,
    })
}

fn hash(value: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);

    hasher.finish()
}
