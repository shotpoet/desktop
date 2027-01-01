//! 资产详情窗：图片与属性表、版本下拉、提示词、AI 修改、删除确认

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, AssetPatch, MediaSource, Output, Version};

use super::cover::{ImageOptions, asset_image, episode_tags, ring_spinner};
use super::history::version_thumb;
use super::kit::{Kind, menu_item, popup, ring, separator};
use super::picker;
use super::viewer::ViewedImage;
use crate::i18n::{t, t_with};
use crate::store::assets::characters::{Destination, Picture};
use crate::store::{
    AppStore,
    assets::{OpenRequest, asset_episodes, current_version},
};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{compact_credits, icon};

mod character;

pub enum DialogEvent {
    Close,
    View(ViewedImage),
}

/// 属性表里能改的项
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Style,
    Medium,
    Layout,
    Name,
    Tags,
}

impl Field {
    fn limit(self) -> usize {
        match self {
            Field::Tags => 4 * 26,
            _ => 80,
        }
    }
}

/// 提示词的字数上限
const MAX_PROMPT: usize = 4000;
/// 上传版本只收这几种图片，单个不超过 20 MB
const MAX_IMAGE: usize = 20 << 20;

pub struct AssetDialog {
    store: Entity<AppStore>,
    key: String,
    selected: i64,
    last_current: i64,
    /// 资产被删除后保留最后的内容直到窗口关闭
    last: Option<Asset>,
    editing: bool,
    menu: bool,
    picking: bool,
    picture: Option<Picture>,
    character: Option<character::Form>,
    field: Option<Field>,
    field_input: Entity<InputState>,
    prompt_editing: bool,
    prompt_input: Entity<TextareaState>,
    prompt_saved: String,
    prompt_version: i64,
    ai_input: Entity<TextareaState>,
    focus: FocusHandle,
    focused: bool,
    dismissed: Option<std::time::Instant>,
}

impl EventEmitter<DialogEvent> for AssetDialog {}

impl AssetDialog {
    pub fn new(store: Entity<AppStore>, request: OpenRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let asset = store.read(cx).board.as_ref().and_then(|board| board.assets.iter().find(|asset| asset.key == request.key)).cloned();
        let current = asset.as_ref().map_or(0, |asset| asset.current);
        let selected = match (request.version, asset.as_ref()) {
            (Some(number), Some(asset)) if asset.versions.iter().any(|version| version.number == number) => number,
            _ => current,
        };
        let name = asset.as_ref().map(|asset| asset.name.clone()).unwrap_or_default();

        let field_input = cx.new(|cx| InputState::new(window, cx));
        field_input.update(cx, |input, cx| input.set_text_align(TextAlign::Right, cx));
        let prompt_input = cx.new(|cx| TextareaState::new(window, cx));
        let ai_input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t_with("agent.assets.agentPlaceholder", &[("name", name)])));

        cx.observe(&store, |this, store, cx| {
            let exists = store.read(cx).board.as_ref().is_some_and(|board| board.assets.iter().any(|asset| asset.key == this.key));

            if !exists && this.last.is_some() && store.read(cx).board.is_some() {
                cx.emit(DialogEvent::Close);
            }

            cx.notify();
        })
        .detach();
        cx.subscribe_in(&field_input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_field(window, cx),
            _ => {}
        })
        .detach();
        cx.subscribe_in(&prompt_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Blur) {
                this.finish_prompt(window, cx);
            }
        })
        .detach();

        let mut this = Self {
            store,
            key: request.key,
            selected,
            last_current: current,
            last: asset,
            editing: request.edit,
            menu: false,
            picking: false,
            picture: None,
            character: None,
            field: None,
            field_input,
            prompt_input,
            prompt_editing: false,
            prompt_saved: String::new(),
            prompt_version: -1,
            ai_input,
            focus: cx.focus_handle(),
            focused: false,
            dismissed: None,
        };

        if request.edit {
            this.focused = true;
            this.ai_input.update(cx, |input, cx| input.focus(window, cx));
        }

        this
    }

    fn asset(&self, cx: &App) -> Option<Asset> {
        self.store.read(cx).board.as_ref().and_then(|board| board.assets.iter().find(|asset| asset.key == self.key)).cloned()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DialogEvent::Close);
    }

    fn dismiss_menus(&mut self, cx: &mut Context<Self>) {
        self.menu = false;
        self.picking = false;
        self.picture = None;
        self.dismissed = Some(std::time::Instant::now());
        cx.notify();
    }

    fn recently_dismissed(&self) -> bool {
        self.dismissed.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(200))
    }

    fn start_field(&mut self, field: Field, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.field = Some(field);
        self.field_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn cancel_field(&mut self, cx: &mut Context<Self>) {
        self.field = None;
        cx.notify();
    }

    /// 保存属性：按键结束与随后的失焦只处理一次
    fn commit_field(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.field.take() else { return };
        let Some(asset) = self.asset(cx) else { return };
        let text = self.field_input.read(cx).value().to_string();
        let next: String = text.trim().chars().take(field.limit()).collect();
        let patch = match field {
            Field::Style if next != asset.style => AssetPatch { style: Some(next), ..Default::default() },
            Field::Medium if next != asset.medium => AssetPatch { medium: Some(next), ..Default::default() },
            Field::Layout if next != asset.layout => AssetPatch { layout: Some(next), ..Default::default() },
            Field::Name if !next.is_empty() && next != asset.name => AssetPatch { name: Some(next), ..Default::default() },
            Field::Tags => {
                let tags = split_tags(&next);

                if tags == asset.tags {
                    cx.notify();
                    return;
                }

                AssetPatch { tags: Some(tags), ..Default::default() }
            }
            _ => {
                cx.notify();
                return;
            }
        };
        let key = self.key.clone();

        self.store.update(cx, |store, cx| store.asset_update(&key, patch, cx));
        cx.notify();
    }

    fn start_prompt(&mut self, version: &Version, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).assets.saving_prompt.contains(&format!("{}:{}", self.key, version.number)) {
            return;
        }

        self.prompt_editing = true;
        self.prompt_version = version.number;
        self.prompt_saved = version.prompt.clone();
        self.prompt_input.update(cx, |input, cx| {
            input.set_value(version.prompt.clone(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// 结束提示词编辑并保存
    fn finish_prompt(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.prompt_editing {
            return;
        }

        self.prompt_editing = false;

        let value: String = self.prompt_input.read(cx).value().to_string().chars().take(MAX_PROMPT).collect();

        if value != self.prompt_saved {
            let key = self.key.clone();
            let number = self.prompt_version;

            self.store.update(cx, |store, cx| store.asset_save_prompt(&key, number, value, cx));
        }

        cx.notify();
    }

    fn send_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.ai_input.read(cx).value().to_string();

        if text.trim().is_empty() {
            return;
        }

        let key = self.key.clone();
        let this = cx.entity();

        self.ai_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.store.update(cx, |store, cx| {
            store.asset_ask(&key, text, cx, move |_, ok, cx| {
                if ok {
                    this.update(cx, |this, cx| this.close(cx));
                }
            })
        });
    }

    fn upload(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        let store = self.store.clone();
        let key = self.key.clone();

        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let mime = match path.extension().map(|extension| extension.to_string_lossy().to_lowercase()).as_deref() {
                Some("png") => "image/png",
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("webp") => "image/webp",
                _ => {
                    store.update(cx, |store, cx| store.assets_toast(t("agent.assets.unsupported"), false, cx));
                    return;
                }
            };
            let bytes = cx.background_executor().spawn(async move { std::fs::read(path) }).await;

            match bytes {
                Ok(bytes) if bytes.len() <= MAX_IMAGE => {
                    let source = MediaSource::File { name, mime: mime.to_owned(), bytes };

                    store.update(cx, |store, cx| store.asset_add_version(&key, source, cx));
                }
                Ok(_) => {
                    store.update(cx, |store, cx| store.assets_toast(t("agent.assets.tooLarge"), false, cx));
                }
                Err(_) => {
                    store.update(cx, |store, cx| store.assets_toast(t("agent.assets.uploadFailed"), false, cx));
                }
            }
        })
        .detach();
    }

    fn version_menu(&self, p: Palette, asset: &Asset, selected: Option<&Version>, cx: &mut Context<Self>) -> AnyElement {
        let source = self.store.read(cx);
        let picture = selected.and_then(|version| source.character_picture(asset, version));
        let mut versions: Vec<&Version> = asset.versions.iter().collect();

        versions.sort_by_key(|version| std::cmp::Reverse(version.number));

        let rows: Vec<AnyElement> = versions
            .iter()
            .map(|version| {
                let number = version.number;
                let chosen = selected.is_some_and(|item| item.number == number);
                let missing = version.status == "ready" && source.media(version).missing;
                let state = if number == asset.current {
                    Some(t("agent.assets.current"))
                } else if version.status == "pending" {
                    Some(t("agent.assets.generating"))
                } else if version.status == "failed" {
                    Some(t("agent.assets.failed"))
                } else if missing {
                    Some(t("agent.assets.fileRemoved"))
                } else {
                    None
                };

                menu_item(SharedString::from(format!("version-{number}")), p)
                    .when(chosen, |row| row.bg(p.surface_hover))
                    .child(version_thumb(source, p, version, 24., 0.))
                    .child(div().flex_1().min_w_0().truncate().child(t_with("agent.assets.version", &[("number", number.to_string())])))
                    .when_some(state, |row, state| row.child(div().flex_none().t_caption().text_color(p.tertiary).child(state)))
                    .child(div().size(px(16.)).flex_none().child(icon("check", 16, if chosen { p.accent } else { alpha_zero(p) })))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = number;
                        this.menu = false;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        let has_versions = !rows.is_empty();

        deferred(
            div()
                .absolute()
                .top(px(40.))
                .right_0()
                .w(px(240.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_menus(cx)))
                .child(
                    popup(p)
                        .id("version-list")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .when(has_versions, |list| list.children(rows).child(separator(p)))
                        .child(
                            menu_item("upload-version", p)
                                .child(icon("upload", 20, p.primary))
                                .child(div().flex_1().truncate().child(t("agent.assets.uploadVersion")))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.menu = false;
                                    this.upload(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            menu_item("pick-library", p)
                                .child(icon("store", 20, p.primary))
                                .child(div().flex_1().truncate().child(t("agent.assets.pickFromLibrary")))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.menu = false;
                                    this.picking = true;
                                    this.store.update(cx, |store, cx| store.load_library(cx));
                                    cx.notify();
                                })),
                        )
                        .when_some(picture, |list, picture| {
                            list.child(
                                menu_item("save-to-characters", p)
                                    .child(icon("asset-character", 20, p.primary))
                                    .child(div().flex_1().truncate().child(t("canvasLibrary.saveLook")))
                                    .child(icon("chevron-right", 16, p.secondary))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.menu = false;
                                        this.picture = Some(picture.clone());
                                        this.store.update(cx, |store, cx| store.open_characters(true, cx));
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(separator(p))
                        .child(
                            menu_item("delete-asset", p)
                                .child(icon("delete", 20, p.warning))
                                .child(div().flex_1().truncate().text_color(p.warning).child(t("agent.assets.deleteAsset")))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.menu = false;
                                    let key = this.key.clone();

                                    this.store.update(cx, |store, cx| store.asset_delete_probe(&key, cx));
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .with_priority(100)
        .into_any_element()
    }

    fn property_row(
        &self,
        p: Palette,
        field: Field,
        label: String,
        value: String,
        edit_value: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = self.field == Some(field);
        let shown = if value.is_empty() { "—".to_owned() } else { value.clone() };

        div()
            .h(px(32.))
            .flex_none()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_4()
            .border_b_1()
            .border_color(p.alpha2)
            .child(div().flex_none().t_caption().text_color(p.tertiary).child(label.clone()))
            .child(div().flex_1().min_w_0().h_flex().justify_end().child(if editing {
                div()
                    .h(px(24.))
                    .w_full()
                    .min_w_0()
                    .px(px(8.))
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .t_caption()
                    .text_color(p.primary)
                    .child(Input::new(&self.field_input).appearance(false).bordered(false).focus_bordered(false).h(px(24.)))
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("field-{}", label)))
                    .mr(px(-8.))
                    .h(px(24.))
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .rounded(px(8.))
                    .truncate()
                    .t_caption()
                    .text_color(if value.is_empty() { p.disabled } else { p.primary })
                    .cursor_pointer()
                    .wash(p.alpha1)
                    .child(shown)
                    .on_click(cx.listener(move |this, _, window, cx| this.start_field(field, edit_value.clone(), window, cx)))
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn properties(&self, p: Palette, asset: &Asset, version: Option<&Version>, cx: &mut Context<Self>) -> AnyElement {
        let ratio = version.and_then(|version| {
            let media = self.store.read(cx).media(version);

            (version.status == "ready").then(|| media.output.as_ref().and_then(ratio_of)).flatten()
        });

        div()
            .mt_4()
            .v_flex()
            .child(self.property_row(p, Field::Style, t("agent.assets.style"), asset.style.clone(), asset.style.clone(), cx))
            .child(self.property_row(p, Field::Medium, t("agent.assets.medium"), asset.medium.clone(), asset.medium.clone(), cx))
            .child(self.property_row(p, Field::Layout, t("agent.assets.layout"), asset.layout.clone(), asset.layout.clone(), cx))
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .border_b_1()
                    .border_color(p.alpha2)
                    .child(div().flex_none().t_caption().text_color(p.tertiary).child(t("agent.assets.aspectRatio")))
                    .child(div().truncate().t_caption().text_color(p.primary).child(ratio.unwrap_or_else(|| "—".to_owned()))),
            )
            .child(self.property_row(p, Field::Name, t("agent.assets.fieldName"), asset.name.clone(), asset.name.clone(), cx))
            .child(self.property_row(p, Field::Tags, t("agent.assets.tags"), asset.tags.join(" • "), asset.tags.join(", "), cx))
            .into_any_element()
    }

    fn section_bar(p: Palette, title: String, hint: Option<String>) -> Div {
        div()
            .h(px(28.))
            .flex_none()
            .h_flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .border_b_1()
            .border_color(p.alpha2)
            .child(div().t_body().text_color(p.secondary).child(title))
            .when_some(hint, |bar, hint| bar.child(div().mt(px(2.)).truncate().t_caption().text_color(p.disabled).child(hint)))
    }

    fn prompt_panel(&self, p: Palette, asset: &Asset, version: Option<&Version>, cx: &mut Context<Self>) -> AnyElement {
        let saving =
            version.is_some_and(|version| self.store.read(cx).assets.saving_prompt.contains(&format!("{}:{}", asset.key, version.number)));
        let hint = match version {
            None => None,
            Some(_) if saving => Some(t("agent.assets.saving")),
            Some(_) if self.prompt_editing => Some(format!("{} / {MAX_PROMPT}", self.prompt_input.read(cx).value().chars().count())),
            Some(_) => Some(t("agent.assets.promptHint")),
        };
        let bar = Self::section_bar(p, t("agent.assets.prompt"), hint);
        let body = match version {
            None => div().pt(px(32.)).t_body().text_color(p.tertiary).child(t("agent.assets.noVersion")).into_any_element(),
            Some(_) if self.prompt_editing => div()
                .flex_1()
                .min_h_0()
                .pt(px(32.))
                .t_body()
                .child(Textarea::new(&self.prompt_input).appearance(false).bordered(false).h_full())
                .into_any_element(),
            Some(version) => {
                let version = version.clone();
                let text = version.prompt.clone();

                div()
                    .id(SharedString::from(format!("prompt-{}", version.key)))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pt(px(32.))
                    .opacity(if saving { 0.5 } else { 1.0 })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() >= 2 {
                            this.start_prompt(&version, window, cx);
                        }
                    }))
                    .child(if text.trim().is_empty() {
                        div().t_body().text_color(p.disabled).child(t("agent.assets.noPrompt")).into_any_element()
                    } else {
                        prompt_blocks(p, &text)
                    })
                    .into_any_element()
            }
        };

        div().v_flex().flex_1().min_h_0().child(bar).child(body).into_any_element()
    }
}

fn alpha_zero(p: Palette) -> Rgba {
    Rgba { a: 0.0, ..p.accent }
}

/// Tags 的输入：以中英文逗号或 `•` 分隔，去掉空项，至多 4 项、每项至多 24 个字符
fn split_tags(value: &str) -> Vec<String> {
    value
        .split([',', '，', '•'])
        .map(|item| item.trim().chars().take(24).collect::<String>())
        .filter(|item| !item.is_empty())
        .take(4)
        .collect()
}

/// 所选版本图片的宽高比：与常用比例相差 3% 以内时写成该比例，否则写成宽 × 高
fn ratio_of(output: &Output) -> Option<String> {
    if output.width <= 0 || output.height <= 0 {
        return None;
    }

    const COMMON: [(f32, f32); 11] =
        [(21., 9.), (16., 9.), (3., 2.), (4., 3.), (5., 4.), (1., 1.), (4., 5.), (3., 4.), (2., 3.), (9., 16.), (9., 21.)];
    let value = output.width as f32 / output.height as f32;

    COMMON
        .iter()
        .find(|(w, h)| (w / h / value - 1.0).abs() <= 0.03)
        .map(|(w, h)| format!("{w}:{h}"))
        .or_else(|| Some(format!("{} × {}", output.width, output.height)))
}

/// 提示词的块：以 `# ` 开头的行，或独占一行、以冒号结尾且不超过 40 个字符的行是小标题，连续的非空行合成段落
fn prompt_blocks(p: Palette, text: &str) -> AnyElement {
    let mut blocks: Vec<(bool, String)> = Vec::new();
    let mut lines: Vec<&str> = Vec::new();

    let flush = |blocks: &mut Vec<(bool, String)>, lines: &mut Vec<&str>| {
        if !lines.is_empty() {
            blocks.push((false, lines.join("\n")));
            lines.clear();
        }
    };

    for line in text.split('\n') {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            flush(&mut blocks, &mut lines);
        } else if trimmed.starts_with("# ")
            || (trimmed.chars().count() > 1 && trimmed.chars().count() <= 40 && (trimmed.ends_with(':') || trimmed.ends_with('：')))
        {
            flush(&mut blocks, &mut lines);
            blocks.push((true, trimmed.to_owned()));
        } else {
            lines.push(line);
        }
    }

    flush(&mut blocks, &mut lines);

    div()
        .v_flex()
        .pb(px(8.))
        .children(blocks.into_iter().enumerate().map(|(index, (heading, text))| {
            if heading {
                div()
                    .mb(px(12.))
                    .when(index > 0, |block| block.mt(px(24.)))
                    .t_heading()
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.primary)
                    .child(text)
                    .into_any_element()
            } else {
                div().when(index > 0, |block| block.mt(px(8.))).t_body().text_color(p.primary).child(text).into_any_element()
            }
        }))
        .into_any_element()
}

fn pill_button(id: &'static str) -> Stateful<Div> {
    div().id(id).h(px(36.)).flex_none().flex().items_center().rounded(px(12.)).cursor_pointer()
}

impl Render for AssetDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }

        let p = cx.theme();
        let asset = match self.asset(cx) {
            Some(asset) => {
                self.last = Some(asset.clone());
                asset
            }
            None => match self.last.clone() {
                Some(asset) => asset,
                None => return div().into_any_element(),
            },
        };

        // 当前版本变化时（新加的版本、Agent 生成的新版本）显示它
        if asset.current != self.last_current {
            self.last_current = asset.current;
            self.selected = asset.current;
            self.picture = None;
        }

        let kind = Kind::of(&asset.kind);
        let version = asset
            .versions
            .iter()
            .find(|item| item.number == self.selected)
            .or_else(|| asset.versions.iter().find(|item| item.number == asset.current))
            .or(asset.versions.last())
            .cloned();
        if let Some(version) = version.as_ref() {
            let key = self.store.read(cx).media(version).image_key(1024);

            if let Some(key) = key.filter(|key| self.store.read(cx).images.get(key).is_none()) {
                self.store.update(cx, |store, cx| store.load_image(&key, cx));
            }
        }

        let viewport = window.viewport_size();
        let width = f32::from(viewport.width).min(832.0) - 32.0;
        let width = width.min(800.0);
        let height = (f32::from(viewport.height) - 32.0).min(600.0);
        let (adoptable, uploading, deleting, appearances, probe, pending_cover) = {
            let source = self.store.read(cx);
            let adoptable = version
                .as_ref()
                .is_some_and(|version| version.number != asset.current && version.status == "ready" && !source.media(version).missing);
            let appearances =
                source.board.as_ref().map(|board| asset_episodes(board).remove(&asset.key).unwrap_or_default()).unwrap_or_default();
            let probe = source.assets.delete_probe.clone().filter(|(key, _)| key == &asset.key);
            let pending = version.as_ref().is_some_and(|version| version.status == "pending");

            (
                adoptable,
                source.assets.adding.contains(&asset.key) || source.assets.characters.saving,
                source.assets.deleting,
                appearances,
                probe,
                pending,
            )
        };

        if pending_cover {
            window.request_animation_frame();
        }

        let this = cx.entity();
        let options = {
            let this = this.clone();
            let asset = asset.clone();
            let number = version.as_ref().map(|version| version.number);

            ImageOptions {
                number,
                relocatable: true,
                edge: 1024,
                on_open: Some(Rc::new(move |file: &str, _, cx: &mut App| {
                    let file = file.to_owned();
                    let asset = asset.clone();

                    this.update(cx, |this, cx| {
                        let source = this.store.read(cx);
                        let Some(version) = asset.versions.iter().find(|item| Some(item.number) == number) else { return };
                        let media = source.media(version);
                        let (width, height) = media.output.as_ref().map_or((0, 0), |output| (output.width, output.height));
                        let preview = media.image_key(1024);

                        cx.emit(DialogEvent::View(ViewedImage {
                            preview,
                            file,
                            label: format!(
                                "{} · {}",
                                asset.name,
                                t_with("agent.assets.versionTag", &[("number", number.unwrap_or(0).to_string())])
                            ),
                            width,
                            height,
                        }));
                    });
                })),
                on_relocate: Some({
                    let store = self.store.clone();

                    Rc::new(move |output: &str, _, cx: &mut App| {
                        let output = output.to_owned();

                        store.update(cx, |store, cx| store.asset_relocate(&output, cx));
                    })
                }),
                ..Default::default()
            }
        };
        let image = asset_image(self.store.read(cx), p, &asset, &options);

        let title_bar = div()
            .h(px(60.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .pr(px(12.))
            .pl(px(24.))
            .child(
                div()
                    .mr_auto()
                    .min_w_0()
                    .truncate()
                    .t_heading()
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.primary)
                    .child(t(kind.label_key())),
            )
            .when(adoptable, |bar| {
                let number = version.as_ref().map_or(0, |version| version.number);

                bar.child(
                    pill_button("use-version")
                        .px(px(12.))
                        .bg(p.primary)
                        .t_body_strong()
                        .text_color(p.inverse)
                        .child(t("agent.assets.useVersion"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = this.key.clone();

                            this.store.update(cx, |store, cx| store.asset_use_version(&key, number, cx));
                        })),
                )
            })
            .child(
                pill_button("ai-edit")
                    .pr(px(12.))
                    .pl(px(8.))
                    .gap(px(6.))
                    .t_body()
                    .text_color(p.primary)
                    .when(self.editing, |button| button.bg(p.surface_hover))
                    .when(!self.editing, |button| button.wash(p.surface_hover))
                    .child(icon("edit", 20, if self.editing { p.accent } else { p.primary }))
                    .child(t("agent.assets.aiEdit"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.editing = !this.editing;
                        if this.editing {
                            this.ai_input.update(cx, |input, cx| input.focus(window, cx));
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .relative()
                    .child(
                        pill_button("version-menu")
                            .pr(px(6.))
                            .pl(px(12.))
                            .gap(px(6.))
                            .bg(if self.menu { p.surface_pressed } else { p.surface_hover })
                            .t_body()
                            .text_color(p.primary)
                            .opacity(if uploading || deleting { 0.6 } else { 1.0 })
                            .when(!uploading && !deleting, |button| button.wash(p.surface_pressed))
                            .child(match version.as_ref() {
                                Some(version) => version_thumb(self.store.read(cx), p, version, 20., 0.).into_any_element(),
                                None => div()
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("image-sparkle", 12, p.tertiary))
                                    .into_any_element(),
                            })
                            .child(match version.as_ref() {
                                Some(version) => t_with("agent.assets.version", &[("number", version.number.to_string())]),
                                None => t("agent.assets.noVersion"),
                            })
                            .child(if uploading {
                                ring_spinner(p, 16.0, 1.0).into_any_element()
                            } else {
                                icon("chevron-down", 16, p.secondary).into_any_element()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !uploading && !deleting && !this.recently_dismissed() {
                                    this.menu = !this.menu;
                                    this.picking = false;
                                    this.picture = None;
                                }
                                cx.notify();
                            })),
                    )
                    .when(self.menu, |wrapper| wrapper.child(self.version_menu(p, &asset, version.as_ref(), cx)))
                    .when_some(self.picture.as_ref(), |wrapper, picture| {
                        let outside = this.clone();
                        let choose = this.clone();
                        wrapper.child(picker::characters(
                            p,
                            &self.store,
                            cx,
                            Some(&picture.image),
                            move |_, _, cx| outside.update(cx, |this, cx| this.dismiss_menus(cx)),
                            move |key, window, cx| choose.update(cx, |this, cx| this.choose_character(key, window, cx)),
                        ))
                    })
                    .when(self.picking, |wrapper| {
                        let this = this.clone();
                        let outside = this.clone();
                        let key = asset.key.clone();
                        let store = self.store.clone();

                        wrapper.child(picker::picker(
                            p,
                            &self.store,
                            cx,
                            true,
                            move |_, _, cx| outside.update(cx, |this, cx| this.dismiss_menus(cx)),
                            move |image, _, cx| {
                                this.update(cx, |this, cx| {
                                    if !this.picking {
                                        return;
                                    }
                                    this.picking = false;
                                    store.update(cx, |store, cx| store.asset_add_version(&key, MediaSource::Library(image.id.clone()), cx));
                                    cx.notify();
                                });
                            },
                        ))
                    }),
            )
            .child(
                div()
                    .id("dialog-close")
                    .size(px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .child(icon("close", 20, p.primary))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );

        let left = div()
            .w(px(320.))
            .flex_none()
            .v_flex()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(320. / kind.aspect()))
                    .flex_none()
                    .overflow_hidden()
                    .rounded(px(16.))
                    .bg(p.surface_hover)
                    .shadow(ring(p))
                    .child(image),
            )
            .child(self.properties(p, &asset, version.as_ref(), cx));

        let right = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .pt(px(if appearances.is_empty() { 14. } else { 2. }))
            .when(!appearances.is_empty(), |column| {
                column.child(
                    div()
                        .mb(px(22.))
                        .flex_none()
                        .v_flex()
                        .child(div().t_body().text_color(p.secondary).child(t("agent.assets.appearsIn")))
                        .child(div().mt(px(8.)).child(episode_tags(p, &appearances, true, 0.))),
                )
            })
            .child(if self.editing {
                let ai = div().v_flex().flex_1().min_h_0().child(Self::section_bar(p, t("agent.assets.aiEdit"), None)).child(
                    div()
                        .mt_4()
                        .v_flex()
                        .gap(px(8.))
                        .p(px(12.))
                        .rounded(px(20.))
                        .bg(p.surface)
                        .shadow(p.popover())
                        .child(Textarea::new(&self.ai_input).appearance(false).bordered(false).h(px(120.)))
                        .child(
                            div().h_flex().justify_end().child(
                                div()
                                    .id("ai-send")
                                    .size(px(36.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(10.))
                                    .bg(p.primary)
                                    .cursor_pointer()
                                    .child(icon("arrow-up", 20, p.inverse))
                                    .on_click(cx.listener(|this, _, window, cx| this.send_ai(window, cx))),
                            ),
                        ),
                );

                ai.into_any_element()
            } else {
                self.prompt_panel(p, &asset, version.as_ref(), cx)
            });

        let popup_box = div()
            .relative()
            .w(px(width))
            .h(px(height))
            .v_flex()
            .overflow_hidden()
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .occlude()
            .child(title_bar)
            .child(
                div().flex_1().min_h_0().h_flex().items_stretch().gap(px(40.)).px(px(24.)).pb(px(24.)).mt(px(-2.)).child(left).child(right),
            );

        let delete = probe.map(|(_, shots)| {
            let source = self.store.read(cx);
            let names: Vec<String> = shots.iter().map(|key| shot_name(source, key)).collect();
            let text = if names.is_empty() {
                t("agent.assets.deleteTextNone")
            } else {
                t_with("agent.assets.deleteText", &[("shots", names.join(", "))])
            };
            let store = self.store.clone();
            let key = asset.key.clone();
            let close = {
                let store = store.clone();

                move |cx: &mut App| {
                    store.update(cx, |store, cx| {
                        store.assets.delete_probe = None;
                        cx.notify();
                    })
                }
            };

            super::kit::confirm(
                p,
                t_with("agent.assets.deleteTitle", &[("name", asset.name.clone())]),
                text,
                t("agent.assets.delete"),
                true,
                move |cx| store.update(cx, |store, cx| store.asset_delete(&key, cx)),
                close,
            )
        });

        let _ = (compact_credits, current_version);

        div()
            .id("asset-dialog")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let command = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;

                if let Some(form) = &this.character {
                    if key == "escape" || key == "enter" && command {
                        cx.stop_propagation();
                        if form.is_composing(cx) {
                            return;
                        }
                        if key == "escape" {
                            this.cancel_character(window, cx);
                        } else {
                            this.create_character(cx);
                        }
                    }
                    return;
                }
                if key == "escape" {
                    cx.stop_propagation();

                    if this.field.is_some() {
                        this.cancel_field(cx);
                    } else if this.prompt_editing {
                        this.finish_prompt(window, cx);
                    } else if this.menu || this.picking || this.picture.is_some() {
                        this.dismiss_menus(cx);
                    } else {
                        this.close(cx);
                    }
                } else if key == "enter" && command {
                    if this.prompt_editing {
                        this.finish_prompt(window, cx);
                    } else if this.editing {
                        this.send_ai(window, cx);
                    }
                }
            }))
            .child(
                div()
                    .id("dialog-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(p.overlay_image)
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .with_animation(
                        "dialog-backdrop-in",
                        Animation::new(std::time::Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                        |backdrop, delta| backdrop.opacity(delta),
                    ),
            )
            .child(
                div()
                    .with_animation(
                        "dialog-in",
                        Animation::new(std::time::Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                        |frame, delta| frame.opacity(delta),
                    )
                    .child(popup_box),
            )
            .when_some(delete, |root, confirm| root.child(confirm))
            .when_some(self.character.as_ref(), |root, form| root.child(self.character_form(p, form, cx)))
            .into_any_element()
    }
}

/// 段落的显示名：有名称时为 `序号 名称`，否则为 `第几集 序号`
fn shot_name(store: &AppStore, key: &str) -> String {
    let Some(board) = store.board.as_ref() else { return key.to_owned() };
    let Some(shot) = board.shots.iter().find(|shot| shot.key == key) else { return t("agent.chat.missing") };

    if !shot.name.is_empty() {
        return format!("{:02} {}", shot.number, shot.name);
    }

    let episode = board.episodes.iter().find(|episode| episode.key == shot.episode).map_or(1, |episode| episode.number);

    t_with("agent.cards.shotTarget", &[("episode", format!("{episode:02}")), ("number", format!("{:02}", shot.number))])
}
