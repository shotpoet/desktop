//! 段落的 Prompt 面板：提示词编辑器（资产引用为行内的标签）、撤销与重做、放大编辑、字数与参考主体

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InlineToken, InlineTokenContext, InputContent, InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, Shot, ShotContentPatch, Workspace};

use super::block::{BlockMenu, SegmentBlock};
use super::kit::{MenuRow, Preview, Tip, alpha, dropdown, modal_layer, popup_box, progress_ring};
use super::logic::*;
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::store::AppStore;
use crate::store::assets::{current_version, media_of};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

pub struct PromptState {
    pub editor: Entity<TextareaState>,
    pub dialog: Entity<TextareaState>,
    history: Vec<String>,
    index: usize,
    seen: String,
    saved: String,
    /// 行内编辑器中尚未提交的输入
    dirty: bool,
    /// 保存失败时保留输入，等待再次编辑
    pub(super) unsaved: Option<String>,
    signature: String,
    pub count: usize,
    pub enlarged: bool,
    pub dialog_editing: bool,
    /// 输入 `@` 时的资产选择：是否在放大编辑的弹窗里、`@` 的位置、光标处与已输入的筛选文字
    pub mention: Option<Mention>,
    pub highlight: usize,
    dismissed: Option<usize>,
}

#[derive(Clone, PartialEq)]
pub struct Mention {
    pub dialog: bool,
    pub from: usize,
    pub to: usize,
    pub query: String,
}

/// 提示词转为编辑器内容：`@[资产标识]` 换成资产引用的行内标签，文字是资产名称
pub fn prompt_content(prompt: &str, assets: &[Asset]) -> InputContent {
    let mut text = String::new();
    let mut tokens: Vec<(std::ops::Range<usize>, InlineToken)> = Vec::new();

    for part in parse_prompt(prompt) {
        match part {
            Part::Text(value) => text.push_str(&value),
            Part::Asset(key) => {
                let name = assets
                    .iter()
                    .find(|asset| asset.key == key)
                    .map(|asset| asset.name.clone())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| t("agent.storyboard.removedAsset"));
                let start = text.len();

                text.push_str(&name);
                tokens.push((start..text.len(), InlineToken::new(key, name)));
            }
        }
    }

    let mut content = InputContent::new(text);

    for (range, token) in tokens {
        content = content.with_token(range, token).unwrap_or_else(|_| unreachable!("ranges come from the text just built"));
    }

    content
}

/// 编辑器内容写回提示词：标签换成 `@[资产标识]`
pub fn serialize_prompt(content: &InputContent) -> String {
    let text = content.text().to_string();
    let mut out = String::new();
    let mut last = 0;

    for span in content.tokens() {
        let range = span.range();

        out.push_str(&text[last..range.start]);
        out.push_str(&format!("@[{}]", span.token().id()));
        last = range.end;
    }

    out.push_str(&text[last..]);

    out
}

/// 资产引用的标签：16 的缩略图（圆角 4、1px `background` 描边）与 `accent` 8% 底的资产名；资产已删除时为 `text.tertiary` 的说明
type ChipAsset = (String, String, String, Option<ImageSource>);

fn chip(found: Option<&ChipAsset>, label: SharedString, selected: bool, height: Pixels, p: Palette) -> AnyElement {
    div()
        .h(height)
        .mx(px(2.))
        .h_flex()
        .items_center()
        .gap(px(2.))
        .child(match found {
            Some((_, _, kind, image)) => div()
                .w(px(16.))
                .h(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .overflow_hidden()
                .bg(p.surface_hover)
                .border_1()
                .border_color(p.background)
                .map(|el| match image {
                    Some(source) => el.child(img(source.clone()).size_full().object_fit(ObjectFit::Cover)),
                    None => el.child(icon(asset_kind_icon(kind), 12, p.tertiary)),
                }),
            None => div()
                .w(px(16.))
                .h(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .bg(p.surface_hover)
                .child(icon("image-sparkle", 12, p.tertiary)),
        })
        .child(
            div()
                .h(px(16.))
                .px(px(4.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .t_caption()
                .whitespace_nowrap()
                .when(found.is_some(), |el| el.bg(alpha(p.accent, 0.08)).text_color(p.accent))
                .when(found.is_none(), |el| el.bg(p.alpha1).text_color(p.tertiary))
                .when(selected, |el| el.border_1().border_color(p.accent))
                .child(label),
        )
        .into_any_element()
}

/// 小标题：以 `# ` 开头的行，或不超过 40 个字符、以冒号结尾的行
fn is_heading(line: &str) -> bool {
    let text = line.trim();

    text.starts_with("# ") || (text.chars().count() > 1 && text.chars().count() <= 40 && (text.ends_with(':') || text.ends_with('：')))
}

/// 风格小节的小标题：去掉开头的 `#` 与结尾的冒号后按小写比较
fn is_style_heading(line: &str) -> bool {
    let text = line.trim().trim_start_matches('#').trim().trim_end_matches([':', '：']).trim().to_lowercase();

    ["style", "visual style", "estilo", "estilo visual", "风格", "風格", "画风", "畫風", "スタイル"].contains(&text.as_str())
}

/// 一行文字拆成可换行的单位：连续的英文字母数字为一个，其余逐字；引号中的台词标为 `true`
fn text_units(text: &str) -> Vec<(String, bool)> {
    let mut units = Vec::new();
    let mut quoted = false;
    let mut word = String::new();

    let flush = |word: &mut String, units: &mut Vec<(String, bool)>, quoted: bool| {
        if !word.is_empty() {
            units.push((std::mem::take(word), quoted));
        }
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '\'' || ch == '-' {
            word.push(ch);
            continue;
        }

        flush(&mut word, &mut units, quoted);

        match ch {
            '"' | '\u{201c}' | '\u{201d}' => {
                let open = ch == '"' && !quoted || ch == '\u{201c}';

                if open {
                    quoted = true;
                }

                units.push((ch.to_string(), true));

                if !open {
                    quoted = false;
                }
            }
            _ => units.push((ch.to_string(), quoted)),
        }
    }

    flush(&mut word, &mut units, quoted);

    units
}

/// 放大编辑弹窗的文档式显示：小标题 16/24 粗体，上方 24（第一行除外）、下方 8；空行保留 20 的行高，小标题之后的空行收为 8；
/// 引号中的台词为粗斜体；风格小节连同小标题整节为次要文字色；资产引用为标签
fn doc_view(prompt: &str, table: &[ChipAsset], placeholder: String, p: Palette) -> AnyElement {
    let lines: Vec<&str> = prompt.split('\n').collect();

    if prompt.is_empty() {
        return div().t_body().text_color(p.disabled).child(placeholder).into_any_element();
    }

    let mut muted = false;
    let mut out: Vec<AnyElement> = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        let previous = index.checked_sub(1).map(|before| lines[before]);
        let heading = is_heading(line);

        if line.is_empty() {
            out.push(div().h(px(if previous.is_some_and(is_heading) { 8. } else { 20. })).into_any_element());
            continue;
        }

        if heading {
            muted = is_style_heading(line);

            let first = lines[..index].iter().all(|item| item.is_empty());
            let top = if first {
                0.
            } else if previous.is_some_and(|item| !item.is_empty()) {
                24.
            } else if index >= 2 && is_heading(lines[index - 2]) {
                16.
            } else {
                4.
            };
            let bottom = if lines.get(index + 1).is_some_and(|next| !next.is_empty()) { 8. } else { 0. };

            out.push(
                div()
                    .mt(px(top))
                    .mb(px(bottom))
                    .t_heading()
                    .font_weight(FontWeight::BOLD)
                    .text_color(if muted { p.secondary } else { p.primary })
                    .child(line.trim().to_owned())
                    .into_any_element(),
            );
            continue;
        }

        let mut pieces: Vec<AnyElement> = Vec::new();

        for part in parse_prompt(line) {
            match part {
                Part::Asset(key) => {
                    let found = table.iter().find(|(item, _, _, _)| *item == key);
                    let label = found.map_or_else(|| t("agent.storyboard.removedAsset"), |(_, name, _, _)| name.clone());

                    pieces.push(chip(found, label.into(), false, px(20.), p));
                }
                Part::Text(text) => {
                    for (unit, quoted) in text_units(&text) {
                        pieces.push(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .when(quoted, |el| el.font_weight(FontWeight::SEMIBOLD).italic())
                                .child(unit)
                                .into_any_element(),
                        );
                    }
                }
            }
        }

        out.push(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .t_body()
                .text_color(if muted { p.secondary } else { p.primary })
                .children(pieces)
                .into_any_element(),
        );
    }

    div().v_flex().w_full().children(out).into_any_element()
}

/// 给包着编辑器的元素挂上 `@` 选择的按键接管
fn mention_keys(element: Stateful<Div>, cx: &mut Context<SegmentBlock>) -> Stateful<Div> {
    use gpui_kit::component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp};

    element
        .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
            if this.mention_key("down", window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
            if this.mention_key("up", window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &Enter, window, cx| {
            if this.mention_key("enter", window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
            if this.mention_key("tab", window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
            if this.mention_key("escape", window, cx) {
                cx.stop_propagation();
            }
        }))
}

fn signature(assets: &[Asset]) -> String {
    assets.iter().map(|asset| format!("{}:{}", asset.key, asset.name)).collect::<Vec<_>>().join("|")
}

impl PromptState {
    pub fn new(key: &str, store: &Entity<AppStore>, window: &mut Window, cx: &mut Context<SegmentBlock>) -> Self {
        let (prompt, assets) = {
            let store = store.read(cx);
            let board = store.board.as_ref();

            (
                board.and_then(|board| board.shots.iter().find(|shot| shot.key == key)).map(|shot| shot.prompt.clone()).unwrap_or_default(),
                board.map(|board| board.assets.clone()).unwrap_or_default(),
            )
        };
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.storyboard.promptPlaceholder")).auto_grow(1, 40));
        let dialog = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.storyboard.promptPlaceholder")));
        let content = prompt_content(&prompt, &assets);
        let count = content.text().chars().count();

        editor.update(cx, |state, cx| state.set_value(content.clone(), window, cx));
        dialog.update(cx, |state, cx| state.set_value(content, window, cx));

        for (state, dialog_view) in [(editor.clone(), false), (dialog.clone(), true)] {
            cx.subscribe_in(&state, window, move |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.prompt_changed(state, dialog_view, window, cx),
                InputEvent::Blur if !dialog_view => this.finish_prompt(cx),
                InputEvent::PressEnter { secondary: true, .. } => window.blur(cx),
                _ => {}
            })
            .detach();
        }

        Self {
            editor,
            dialog,
            history: vec![prompt.clone()],
            index: 0,
            seen: prompt.clone(),
            saved: prompt,
            dirty: false,
            unsaved: None,
            signature: signature(&assets),
            count,
            enlarged: false,
            dialog_editing: false,
            mention: None,
            highlight: 0,
            dismissed: None,
        }
    }

    pub fn focus_end(&mut self, window: &mut Window, cx: &mut Context<SegmentBlock>) {
        self.editor.update(cx, |state, cx| state.focus(window, cx));
    }

    fn shown<'a>(&'a self, shot: &'a Shot) -> &'a str {
        self.unsaved.as_deref().unwrap_or(&shot.prompt)
    }
}

impl SegmentBlock {
    fn board_assets(&self, cx: &App) -> Vec<Asset> {
        self.store.read(cx).board.as_ref().map(|board| board.assets.clone()).unwrap_or_default()
    }

    fn prompt_changed(&mut self, state: &Entity<TextareaState>, dialog: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if !dialog {
            self.prompt.dirty = true;
        }
        self.prompt.count = state.read(cx).content().text().chars().count();
        self.detect_mention(state, dialog, cx);
        cx.notify();
    }

    /// 光标前紧挨着 `@` 与不含空白的筛选文字时打开资产选择；`@` 不跨过资产引用
    fn detect_mention(&mut self, state: &Entity<TextareaState>, dialog: bool, cx: &mut Context<Self>) {
        let state = state.read(cx);
        let content = state.content();
        let text = content.text().to_string();
        let cursor = state.cursor().min(text.len());
        let tokens: Vec<std::ops::Range<usize>> = content.tokens().iter().map(|span| span.range()).collect();
        let mut found = None;
        let mut count = 0;

        for (index, ch) in text[..cursor].char_indices().rev() {
            if tokens.iter().any(|range| index >= range.start && index < range.end) || ch.is_whitespace() {
                break;
            }

            count += 1;

            if ch == '@' {
                found = Some(index);
                break;
            }

            if count > 41 {
                break;
            }
        }

        let next = found.map(|from| Mention { dialog, from, to: cursor, query: text[from + 1..cursor].to_owned() });

        if self.prompt.dismissed == next.as_ref().map(|mention| mention.from) && next.is_some() {
            return;
        }

        if next.is_none() {
            self.prompt.dismissed = None;
        }

        if self.prompt.mention != next {
            self.prompt.highlight = 0;
            self.prompt.mention = next;
        }
    }

    /// 选中资产：把 `@` 与筛选文字换成资产引用的标签，其后补一个空格
    fn insert_mention(&mut self, asset: &Asset, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mention) = self.prompt.mention.take() else { return };
        let editor = if mention.dialog { self.prompt.dialog.clone() } else { self.prompt.editor.clone() };
        let token = InlineToken::new(asset.key.clone(), asset.name.clone());

        editor.update(cx, |state, cx| {
            if state.replace_range_with_token(mention.from..mention.to, token, window, cx).is_ok() {
                state.insert(" ", window, cx);
            }
        });
        cx.notify();
    }

    fn mention_items(&self, assets: &[Asset]) -> Vec<Asset> {
        let Some(mention) = &self.prompt.mention else { return Vec::new() };
        let query = mention.query.trim().to_lowercase();

        assets
            .iter()
            .filter(|asset| {
                query.is_empty()
                    || asset.name.to_lowercase().contains(&query)
                    || t(asset_kind_label(&asset.kind)).to_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    }

    /// `@` 选择打开时接管上下键、回车、Tab 与 Esc；返回是否已处理
    fn mention_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.prompt.mention.is_none() {
            return false;
        }

        let assets = self.board_assets(cx);
        let items = self.mention_items(&assets);

        match key {
            "down" | "up" if !items.is_empty() => {
                let step = if key == "down" { 1 } else { items.len() - 1 };

                self.prompt.highlight = (self.prompt.highlight + step) % items.len();
                cx.notify();

                true
            }
            "enter" | "tab" if !items.is_empty() => {
                let asset = items[self.prompt.highlight.min(items.len() - 1)].clone();

                self.insert_mention(&asset, window, cx);

                true
            }
            "escape" => {
                self.prompt.dismissed = self.prompt.mention.as_ref().map(|mention| mention.from);
                self.prompt.mention = None;
                cx.notify();

                true
            }
            _ => false,
        }
    }

    /// `@` 选择面板：停靠在光标处
    fn mention_popup(&mut self, window: &mut Window, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mention = self.prompt.mention.clone()?;
        let board = slim_assets(self.store.read(cx).board.as_ref()?);
        let editor = if mention.dialog { self.prompt.dialog.clone() } else { self.prompt.editor.clone() };

        if !editor.read(cx).focus_handle(cx).is_focused(window) {
            return None;
        }

        let bounds = editor.read(cx).cursor_layout().map(|(bounds, _)| bounds).unwrap_or_default();
        let items = self.mention_items(&board.assets);
        let active = self.prompt.highlight.min(items.len().saturating_sub(1));
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(index, asset)| {
                let image = self.reference_image(&board, asset, cx);
                let picked = asset.clone();

                div()
                    .id(SharedString::from(format!("mention-{}", asset.key)))
                    .h(px(40.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .when(index == active, |el| el.bg(p.surface_hover))
                    .child(
                        div()
                            .w(px(24.))
                            .h(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(p.surface_hover)
                            .map(|el| match image {
                                Some(source) => el.child(img(source).size_full().object_fit(ObjectFit::Cover)),
                                None => el.child(icon(asset_kind_icon(&asset.kind), 12, p.tertiary)),
                            }),
                    )
                    .child(div().flex_1().min_w_0().truncate().t_body().text_color(p.primary).child(asset.name.clone()))
                    .child(div().flex_none().t_caption().text_color(p.tertiary).child(t(asset_kind_label(&asset.kind))))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.prompt.highlight != index {
                            this.prompt.highlight = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.insert_mention(&picked, window, cx)))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let empty_text = t(if board.assets.is_empty() { "agent.storyboard.noAssets" } else { "agent.storyboard.noMatches" });

        Some(
            deferred(
                anchored()
                    .position(point(bounds.left(), bounds.bottom() + px(6.)))
                    .position_mode(AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(16.))
                    .child(
                        popup_box(p)
                            .id("mention-popup")
                            .w(px(256.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div().id("mention-list").v_flex().max_h(px(240.)).overflow_y_scroll().children(rows).when(empty, |el| {
                                    el.child(div().px(px(8.)).py(px(6.)).t_caption().text_color(p.tertiary).child(empty_text))
                                }),
                            ),
                    ),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }

    fn finish_prompt(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.prompt.dirty) {
            let value = serialize_prompt(&self.prompt.editor.read(cx).content());

            self.prompt.mention = None;
            self.commit(value, cx);
            cx.notify();
        }
    }

    /// 编辑后的提示词：超出字数时不保存，保存失败的内容保留在编辑器里
    pub(super) fn commit(&mut self, value: String, cx: &mut Context<Self>) -> bool {
        if value == self.prompt.saved {
            self.prompt.unsaved = None;
            return true;
        }

        let assets = self.board_assets(cx);

        if prompt_text(&value, &assets).chars().count() > MAX_SEGMENT_PROMPT {
            let text = t_with("agent.storyboard.promptTooLong", &[("count", crate::ui::compact_credits(MAX_SEGMENT_PROMPT as i64))]);

            self.prompt.unsaved = Some(value);
            self.store.update(cx, |store, cx| store.sb_toast(text, cx));

            return false;
        }

        self.prompt.unsaved = None;
        self.prompt.saved = value.clone();
        self.prompt.history.truncate(self.prompt.index + 1);
        self.prompt.history.push(value.clone());
        self.prompt.index += 1;

        let key = self.key.clone();
        let failure = t("agent.storyboard.saveFailed");
        let block = cx.entity().downgrade();
        let attempted = self.prompt.index;
        let submitted = value.clone();

        self.store.update(cx, |store, cx| {
            store.save_shot(
                &key,
                ShotContentPatch { prompt: Some(value), ..Default::default() },
                failure,
                move |ok, _, cx| {
                    if !ok {
                        let _ = block.update(cx, |this, cx| {
                            let prompt = &mut this.prompt;
                            if prompt.index == attempted && prompt.saved == submitted && prompt.history.get(attempted) == Some(&submitted) {
                                prompt.unsaved = prompt.history.pop();
                                prompt.index -= 1;
                                prompt.saved = prompt.history[prompt.index].clone();
                                cx.notify();
                            }
                        });
                    }
                },
                cx,
            )
        });

        cx.notify();

        true
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.prompt.index as isize + delta;

        if index < 0 || index as usize >= self.prompt.history.len() {
            return;
        }

        let value = self.prompt.history[index as usize].clone();
        let assets = self.board_assets(cx);
        let key = self.key.clone();
        let previous = self.prompt.index;

        self.prompt.dirty = false;
        self.prompt.unsaved = None;
        self.prompt.index = index as usize;
        self.prompt.saved = value.clone();

        let content = prompt_content(&value, &assets);

        self.prompt.count = content.text().chars().count();
        self.prompt.editor.update(cx, |state, cx| state.set_value(content, window, cx));

        let this = cx.entity().downgrade();
        let failure = t("agent.storyboard.saveFailed");

        self.store.update(cx, |store, cx| {
            store.save_shot(
                &key,
                ShotContentPatch { prompt: Some(value), ..Default::default() },
                failure,
                move |ok, _, cx| {
                    if !ok {
                        let _ = this.update(cx, |this, cx| {
                            if this.prompt.index == index as usize {
                                this.prompt.index = previous;
                                cx.notify();
                            }
                        });
                    }
                },
                cx,
            )
        });
        cx.notify();
    }

    /// 工作台里的提示词变了（Agent 改写、其他页面保存）且不是这里保存的：作为新的一步记入；编辑器没有焦点时换上最新的内容
    fn sync_prompt(&mut self, shot: &Shot, assets: &[Asset], window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.prompt;

        if state.unsaved.as_ref() == Some(&shot.prompt) {
            state.unsaved = None;
        }

        if shot.prompt != state.seen {
            state.seen = shot.prompt.clone();

            if state.history.get(state.index) != Some(&shot.prompt) {
                state.history.truncate(state.index + 1);
                state.history.push(shot.prompt.clone());
                state.index += 1;
            }

            state.saved = shot.prompt.clone();
        }

        let sig = signature(assets);
        let editor = state.editor.clone();
        let focused = editor.read(cx).focus_handle(cx).is_focused(window);

        if !focused && !state.dialog_editing {
            if state.dirty {
                return self.finish_prompt(cx);
            }
            if state.count > MAX_SEGMENT_PROMPT {
                return;
            }

            let current = serialize_prompt(&editor.read(cx).content());

            if current != state.shown(shot) || state.signature != sig {
                let content = prompt_content(state.shown(shot), assets);

                state.count = content.text().chars().count();
                state.signature = sig;
                editor.update(cx, |state, cx| state.set_value(content.clone(), window, cx));
                state.dialog.update(cx, |state, cx| state.set_value(content, window, cx));
            }
        }
    }

    /// 提示词与参考主体使用资产的当前版本，共用工作台和本机预览图缓存
    fn reference_image(&self, board: &Workspace, asset: &Asset, cx: &mut Context<Self>) -> Option<ImageSource> {
        let version = current_version(asset)?;
        if version.status != "ready" {
            return None;
        }
        let store = self.store.read(cx);
        let media = media_of(board, &store.assets, version);
        if media.missing {
            return None;
        }
        let key = media.image_key(320)?;
        let cached = store.images.get(&key).or_else(|| {
            let path = media.output.as_ref()?.image.as_deref()?;
            store.images.get(path).filter(|thumb| !matches!(thumb, Thumb::Failed))
        });
        match cached {
            Some(Thumb::Ready(image)) => Some(ImageSource::Image(image)),
            Some(_) => None,
            None => {
                self.store.update(cx, |store, cx| store.load_image(&key, cx));
                None
            }
        }
    }

    fn reference_table(&self, board: &Workspace, cx: &mut Context<Self>) -> Vec<ChipAsset> {
        board
            .assets
            .iter()
            .map(|asset| (asset.key.clone(), asset.name.clone(), asset.kind.clone(), self.reference_image(board, asset, cx)))
            .collect()
    }

    fn asset_chip(table: Vec<ChipAsset>, p: Palette) -> impl Fn(&InlineTokenContext, &mut Window, &mut App) -> AnyElement + 'static {
        move |context, _, _| {
            let id = context.token().id().to_string();
            let found = table.iter().find(|(key, _, _, _)| *key == id);

            chip(found, context.token().label().clone(), context.is_selected(), context.line_height(), p)
        }
    }

    pub(super) fn render_prompt(&mut self, shot: &Shot, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let Some(board) = self.store.read(cx).board.as_ref().map(slim_assets) else { return div().into_any_element() };
        self.sync_prompt(shot, &board.assets, window, cx);
        let table = self.reference_table(&board, cx);
        let references = self.reference_subject(shot, &table, &board.assets, false, p, cx);

        let count = self.prompt.count;
        let can_undo = self.prompt.index > 0;
        let can_redo = self.prompt.index + 1 < self.prompt.history.len();
        let chip = Self::asset_chip(table, p);
        let panel_button = |id: &'static str, name: &'static str, label: String, enabled: bool| {
            div()
                .id(id)
                .w(px(32.))
                .h(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .when(enabled, |el| el.cursor_pointer().hover(|el| el.bg(p.alpha1)))
                .tip(label, p)
                .child(icon(name, 16, if enabled { p.secondary } else { p.disabled }))
        };

        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .rounded(px(16.))
            .overflow_hidden()
            .bg(p.surface)
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(8.))
                    .pl(px(16.))
                    .child(
                        div()
                            .mr_auto()
                            .t_body_strong()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.primary)
                            .child(t("agent.storyboard.prompt")),
                    )
                    .child(
                        panel_button("prompt-undo", "undo", t("agent.storyboard.undo"), can_undo)
                            .on_click(cx.listener(|this, _, window, cx| this.step(-1, window, cx))),
                    )
                    .child(
                        panel_button("prompt-redo", "redo", t("agent.storyboard.redo"), can_redo)
                            .on_click(cx.listener(|this, _, window, cx| this.step(1, window, cx))),
                    )
                    .child(div().w(px(1.)).h(px(16.)).bg(p.alpha2))
                    .child(panel_button("prompt-enlarge", "fullscreen", t("agent.storyboard.enlarge"), true).on_click(cx.listener(
                        |this, _, window, cx| {
                            let content = this.prompt.editor.read(cx).content();

                            this.prompt.dialog.update(cx, |state, cx| state.set_value(content, window, cx));
                            this.prompt.dialog_editing = false;
                            this.prompt.enlarged = true;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        mention_keys(div().id("prompt-editor"), cx).flex_1().min_h(px(24.)).overflow_hidden().px(px(16.)).child(
                            div()
                                .ml(px(-10.))
                                .mt(px(-10.))
                                .mb(px(-10.))
                                .w_full()
                                .child(Textarea::new(&self.prompt.editor).appearance(false).bordered(false).p(px(0.)).token(chip)),
                        ),
                    )
                    .child(counter(count, p)),
            )
            .child(references)
            .children(self.mention_popup(window, p, cx).filter(|_| !self.prompt.mention.as_ref().is_some_and(|mention| mention.dialog)))
            .into_any_element()
    }

    /// 放大编辑的弹窗：800 x 600
    pub(super) fn render_enlarged(&mut self, shot: &Shot, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.prompt.enlarged {
            return None;
        }

        let p = cx.theme();
        let board = slim_assets(self.store.read(cx).board.as_ref()?);
        let doc_table = self.reference_table(&board, cx);
        let chip = Self::asset_chip(doc_table.clone(), p);
        let size = window.viewport_size();
        let width = (f32::from(size.width) - 32.).min(800.);
        let height = (f32::from(size.height) - 32.).min(600.);
        let editing = self.prompt.dialog_editing;
        let close = {
            let this = cx.entity().downgrade();

            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.close_enlarged(cx));
            }
        };

        let dialog = div()
            .v_flex()
            .w(px(width))
            .h(px(height))
            .rounded(px(20.))
            .overflow_hidden()
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(
                div()
                    .h(px(60.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(12.))
                    .pl(px(24.))
                    .child(div().mr_auto().min_w_0().truncate().t_heading().font_weight(FontWeight::BOLD).child(shot_label(shot)))
                    .child(
                        div()
                            .id("enlarged-close")
                            .w(px(36.))
                            .h(px(36.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(p.surface)
                            .shadow(p.popover())
                            .cursor_pointer()
                            .hover(|el| el.bg(p.surface_hover))
                            .tip(t("common.close"), p)
                            .child(icon("close", 20, p.primary))
                            .on_click(cx.listener(|this, _, _, cx| this.close_enlarged(cx))),
                    ),
            )
            .child(
                div()
                    .mx(px(24.))
                    .mt(px(12.))
                    .pb(px(6.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(16.))
                    .border_b_1()
                    .border_color(p.alpha2)
                    .child(div().mr_auto().t_body().text_color(p.secondary).child(t("agent.storyboard.prompt")))
                    .child(
                        div()
                            .truncate()
                            .t_caption()
                            .text_color(p.disabled)
                            .opacity(if editing { 0. } else { 1. })
                            .child(t("agent.storyboard.promptHint")),
                    ),
            )
            .child(
                mention_keys(div().id("enlarged-body"), cx)
                    .flex_1()
                    .min_h_0()
                    .px(px(24.))
                    .pt(px(32.))
                    .pb(px(24.))
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        if event.click_count() >= 2 && !this.prompt.dialog_editing {
                            this.prompt.dialog_editing = true;
                            this.prompt.dialog.update(cx, |state, cx| state.focus(window, cx));
                            cx.notify();
                        }
                    }))
                    .child(if editing {
                        div()
                            .ml(px(-10.))
                            .mt(px(-10.))
                            .child(
                                Textarea::new(&self.prompt.dialog)
                                    .appearance(false)
                                    .bordered(false)
                                    .p(px(0.))
                                    .h(px(height - 60. - 40. - 28. - 32. - 24. - 97. + 10.))
                                    .token(chip),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .id("doc-scroll")
                            .h(px(height - 60. - 40. - 28. - 32. - 24. - 97.))
                            .overflow_y_scroll()
                            .child(doc_view(self.prompt.shown(shot), &doc_table, t("agent.storyboard.promptPlaceholder"), p))
                            .into_any_element()
                    }),
            )
            .child(counter(self.prompt.count, p))
            .child(self.reference_subject(shot, &doc_table, &board.assets, true, p, cx))
            .children(self.mention_popup(window, p, cx).filter(|_| self.prompt.mention.as_ref().is_some_and(|mention| mention.dialog)));

        Some(modal_layer(window, Some(p.overlay_image), close, dialog).into_any_element())
    }

    pub(super) fn close_enlarged(&mut self, cx: &mut Context<Self>) {
        let value = serialize_prompt(&self.prompt.dialog.read(cx).content());

        if self.prompt.dialog_editing {
            if !self.commit(value, cx) {
                return;
            }
            self.prompt.dirty = false;
        }

        self.prompt.dialog_editing = false;
        self.prompt.enlarged = false;
        cx.notify();
    }

    /// 参考主体：标题行（同步按钮）与 40 的缩略图横排（添加按钮、各参考主体）
    fn reference_subject(
        &mut self,
        shot: &Shot,
        table: &[ChipAsset],
        assets: &[Asset],
        enlarged: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let writable = self.store.read(cx).agent_available();
        let image_for = |asset: &Asset| table.iter().find(|entry| entry.0 == asset.key).and_then(|entry| entry.3.clone());
        let referenced: Vec<String> =
            mentioned_assets(self.prompt.shown(shot)).into_iter().filter(|key| assets.iter().any(|asset| &asset.key == key)).collect();
        let subjects: Vec<&Asset> = shot.assets.iter().filter_map(|key| assets.iter().find(|asset| &asset.key == key)).collect();
        let rest: Vec<&Asset> = assets.iter().filter(|asset| !shot.assets.contains(&asset.key)).collect();
        let out_of_sync = !same_assets(&referenced, &shot.assets);
        let key = self.key.clone();
        let thumb = |asset: &Asset, size: f32, large: bool| -> AnyElement {
            let image = image_for(asset);
            let pending = current_version(asset).is_some_and(|version| version.status == "pending");

            div()
                .w(px(size))
                .h(px(size))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(p.surface_hover)
                .text_color(p.tertiary)
                .map(|el| match image {
                    Some(source) => el.child(img(source).size_full().object_fit(ObjectFit::Cover)),
                    None if pending => el.child(progress_ring(
                        SharedString::from(format!("reference-pending-{}", asset.key)),
                        if large { 20. } else { 16. },
                        p.accent,
                    )),
                    None if large => el.child(
                        div().v_flex().items_center().gap(px(2.)).child(icon(asset_kind_icon(&asset.kind), 16, p.tertiary)).child(
                            div()
                                .t_caption_strong()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.secondary)
                                .child(asset.name.chars().next().map(|c| c.to_string()).unwrap_or_default()),
                        ),
                    ),
                    None => el.child(icon(asset_kind_icon(&asset.kind), 12, p.tertiary)),
                })
                .into_any_element()
        };
        let save_assets = {
            let key = key.clone();

            move |this: &mut Self, keys: Vec<String>, cx: &mut Context<Self>| {
                if !this.store.read(cx).agent_available() || this.shot(cx).is_none_or(|shot| shot.assets == keys) {
                    return;
                }
                let failure = t("agent.storyboard.saveFailed");
                let key = key.clone();

                this.store.update(cx, |store, cx| {
                    store.save_shot(&key, ShotContentPatch { assets: Some(keys), ..Default::default() }, failure, |_, _, _| {}, cx)
                });
            }
        };

        let mut row: Vec<AnyElement> = Vec::new();

        let mut layout_row = None;
        if self.prompt.enlarged == enlarged
            && let Some(frame) = self.layout_frame(shot, p, cx)
        {
            if !enlarged && self.panel_width() < 420. {
                layout_row = Some(div().mx(px(16.)).mb(px(8.)).flex_none().child(frame));
            } else {
                row.push(frame);
                if writable || !subjects.is_empty() {
                    row.push(div().flex_none().w(px(1.)).h(px(24.)).bg(p.alpha2).into_any_element());
                }
            }
        }

        if writable {
            // 添加按钮：列出还没加入的项目资产
            let add_rows: Vec<AnyElement> = rest
                .iter()
                .map(|asset| {
                    let asset_key = asset.key.clone();
                    let save = save_assets.clone();

                    MenuRow::new(SharedString::from(format!("ref-add-{}", asset.key)), asset.name.clone())
                        .leading(thumb(asset, 24., false))
                        .trail(Some(SharedString::from(t(asset_kind_label(&asset.kind)))))
                        .on_select(self.action(cx, move |this, cx| {
                            this.close_menu(cx);
                            let Some(mut shot) = this.shot(cx) else { return };
                            if !shot.assets.contains(&asset_key) {
                                shot.assets.push(asset_key.clone());
                                save(this, shot.assets, cx);
                            }
                        }))
                        .render(p)
                        .into_any_element()
                })
                .collect();
            let empty_text = t(if assets.is_empty() { "agent.storyboard.noAssets" } else { "agent.storyboard.allReferenced" });
            let close = self.action(cx, |this, cx| this.close_menu(cx));

            row.push(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        div()
                            .id("ref-add")
                            .w(px(40.))
                            .h(px(40.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(if self.menu == Some(BlockMenu::Reference) { p.surface_pressed } else { p.surface_hover })
                            .cursor_pointer()
                            .hover(|el| el.bg(p.surface_pressed))
                            .when(self.menu != Some(BlockMenu::Reference), |el| el.tip(t("agent.storyboard.addReference"), p))
                            .child(icon("plus", 16, p.secondary))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(BlockMenu::Reference, cx))),
                    )
                    .when(self.prompt.enlarged == enlarged && self.menu == Some(BlockMenu::Reference), |el| {
                        el.child(dropdown(
                            false,
                            false,
                            40.,
                            close,
                            popup_box(p)
                                .id("reference-add-list")
                                .w(px(256.))
                                .max_h(px(360.))
                                .overflow_y_scroll()
                                .children(add_rows)
                                .when(rest.is_empty(), |el| {
                                    el.child(div().px(px(8.)).py(px(6.)).t_caption().text_color(p.tertiary).child(empty_text))
                                }),
                        ))
                    })
                    .into_any_element(),
            );
        }

        for asset in subjects {
            let asset_key = asset.key.clone();
            let remove_key = asset.key.clone();
            let save = save_assets.clone();
            let group = SharedString::from(format!("ref-{}", asset.key));
            let preview = image_for(asset);

            row.push(
                div()
                    .id(SharedString::from(format!("ref-{}", asset.key)))
                    .group(group.clone())
                    .relative()
                    .w(px(40.))
                    .h(px(40.))
                    .flex_none()
                    .child(
                        div()
                            .id(SharedString::from(format!("ref-open-{}", asset.key)))
                            .size_full()
                            .cursor_pointer()
                            .map(|el| match preview {
                                Some(source) => el.preview(source, p),
                                None => el.tip(asset.name.clone(), p),
                            })
                            .child(thumb(asset, 40., true))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let key = asset_key.clone();

                                let _ = this.host.update(cx, |host, cx| host.open_asset(&key, cx));
                            })),
                    )
                    .when(writable, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("ref-remove-{}", asset.key)))
                                .absolute()
                                .top(px(2.))
                                .right(px(2.))
                                .w(px(16.))
                                .h(px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(p.tertiary)
                                .cursor_pointer()
                                .opacity(0.)
                                .group_hover(group, |el| el.opacity(1.))
                                .tip(t("agent.storyboard.removeReference"), p)
                                .child(icon("close", 12, p.on_image))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let Some(mut shot) = this.shot(cx) else { return };
                                    shot.assets.retain(|key| *key != remove_key);
                                    save(this, shot.assets, cx);
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }

        div()
            .v_flex()
            .flex_none()
            .border_t_1()
            .border_color(p.alpha2)
            .child(
                div()
                    .h(px(40.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(16.))
                    .child(
                        div()
                            .t_caption_strong()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.secondary)
                            .child(t("agent.storyboard.referenceSubject")),
                    )
                    .when(writable, |el| {
                        el.child(
                            div()
                                .id("ref-sync")
                                .relative()
                                .w(px(24.))
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(8.))
                                .cursor_pointer()
                                .hover(|el| el.bg(p.alpha1))
                                .tip(t("agent.storyboard.syncReferences"), p)
                                .child(icon("sync", 16, p.tertiary))
                                .when(out_of_sync, |el| {
                                    el.child(div().absolute().top(px(2.)).right(px(2.)).w(px(6.)).h(px(6.)).rounded_full().bg(p.warning))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    save_assets(this, referenced.clone(), cx);
                                })),
                        )
                    }),
            )
            .children(layout_row)
            .child(
                div()
                    .id(if enlarged { "enlarged-references" } else { "references" })
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .pb(px(16.))
                    .overflow_x_scroll()
                    .children(row),
            )
            .into_any_element()
    }
}

/// 字数：当前数为 `text.secondary`（超出上限时为 `warning`），`/ 4000` 为 `text.tertiary`
fn counter(count: usize, p: Palette) -> impl IntoElement {
    div()
        .h(px(28.))
        .flex_none()
        .h_flex()
        .items_center()
        .justify_end()
        .px(px(8.))
        .t_label()
        .child(
            div()
                .text_color(if count > MAX_SEGMENT_PROMPT { p.warning } else { p.secondary })
                .child(crate::ui::compact_credits(count as i64)),
        )
        .child(div().text_color(p.tertiary).child(format!("\u{a0}/ {MAX_SEGMENT_PROMPT}")))
}
