//! 分镜脚本的内容与编辑。弹窗与节点检查器共用编辑内容、保存队列和协作冲突处理

use super::*;
use crate::canvas::layout::{key, num};
use gpui_kit::component::input::InlineToken;
use shotpoet_core::api::canvas::new_key;
use std::sync::Arc;
use std::time::Instant;

mod assets;
pub(in crate::canvas) mod batch;
mod compose;
mod progress;
mod prompts;
mod shots;
pub(in crate::canvas) mod steps;
mod view;

pub(in crate::canvas) use progress::Progress;

const SHOTS: &str = "shots";
const SCENES: &str = "scenes";
const PEOPLE: &str = "characters";
pub(super) const MAX_SHOTS: usize = 60;
pub(super) const MAX_ELEMENTS: usize = 20;

/// 绑定到脚本某个字段的输入框。`group` 为空时是脚本自身的字段
struct Bound {
    group: &'static str,
    part: String,
    field: &'static str,
    state: Entity<TextareaState>,
    /// 输入框与脚本一致时的内容，脚本在别处改动后据此重新载入
    synced: String,
}

pub(super) struct Sheet {
    node: String,
    editor: EntityId,
    session: Arc<()>,
    revision: usize,
    closing: bool,
    step: usize,
    /// 表格里正在编辑的单元格
    cell: Option<Bound>,
    card: Option<assets::Card>,
    writer: Option<prompts::Writer>,
    folded: HashSet<&'static str>,
    chosen: Option<HashSet<String>>,
    before: Vec<Value>,
    after: Vec<Value>,
    writing: Option<((String, &'static str), Instant)>,
}

fn text(label: &str) -> String {
    t(&format!("composer.script.{label}"))
}
fn id(item: &Value) -> &str {
    string(&item["id"])
}

/// 行操作按文档版本和条目标识匹配。队友改稿后，松开鼠标不会点到移入原位置的分镜
#[derive(Clone)]
struct Row {
    group: &'static str,
    key: SharedString,
    revision: usize,
}

impl Row {
    fn locate(&self, canvas: &Canvas) -> Option<usize> {
        let sheet = canvas.inspector.sheet.as_ref()?;
        let edit = canvas.inspector.active.as_ref()?;
        if sheet.revision != self.revision || !sheet.matches(edit) || canvas.read_only || sheet.closing {
            return None;
        }
        array(&edit.value["script"][self.group]).iter().position(|record| id(record) == self.key.as_ref())
    }
}

fn read(doc: &Value, group: &str, part: &str, field: &str) -> Option<String> {
    let record = if group.is_empty() { doc } else { array(&doc[group]).iter().find(|row| id(row) == part)? };
    Some(string(&record[field]).to_owned())
}

fn write(doc: &mut Value, group: &str, part: &str, field: &str, value: &str) {
    let record =
        if group.is_empty() { Some(doc) } else { doc[group].as_array_mut().and_then(|rows| rows.iter_mut().find(|row| id(row) == part)) };
    let Some(record) = record.and_then(Value::as_object_mut) else { return };
    if value.is_empty() && matches!(field, "size" | "camera" | "light") {
        record.remove(field);
    } else {
        record.insert(field.to_owned(), json!(value));
    }
}

/// 画面提示词按 `@[ID]` 拆开，引用的角色与场景在前，普通文字在后
fn pieces(doc: &Value, value: &str) -> Vec<Result<Value, String>> {
    let mut out = vec![];
    let mut plain = String::new();
    let mut rest = value;
    while let Some((start, tail)) = rest.split_once("@[") {
        let Some((token, end)) = tail.split_once(']') else { break };
        plain.push_str(start);
        if let Some(element) = progress::elements(doc).find(|element| id(element) == token) {
            if !plain.is_empty() {
                out.push(Err(std::mem::take(&mut plain)));
            }
            out.push(Ok(element.clone()));
        } else {
            plain.push_str("@[");
            plain.push_str(token);
            plain.push(']');
        }
        rest = end;
    }
    plain.push_str(rest);
    if !plain.is_empty() {
        out.push(Err(plain));
    }
    out
}

fn title_of(element: &Value) -> String {
    let name = string(&element["name"]).trim();
    if name.is_empty() { t("desktop.canvas.board.unnamed") } else { name.to_owned() }
}

/// 引用换成名称的画面提示词
fn named(doc: &Value, value: &str) -> String {
    pieces(doc, value).into_iter().map(|piece| piece.map_or_else(|text| text, |element| title_of(&element))).collect()
}

fn token(element: &Value) -> InlineToken {
    InlineToken::new(id(element).to_owned(), format!("@{}", title_of(element)))
}

fn rich(doc: &Value, field: &str, value: &str) -> InputContent {
    if field != "image" {
        return InputContent::new(value.to_owned());
    }
    let mut text = String::new();
    let mut tokens = vec![];
    for piece in pieces(doc, value) {
        match piece {
            Ok(element) => {
                let token = token(&element);
                let start = text.len();
                text.push_str(token.label());
                tokens.push((start..text.len(), token));
            }
            Err(plain) => text.push_str(&plain),
        }
    }
    tokens.into_iter().fold(InputContent::new(text), |content, (range, token)| content.clone().with_token(range, token).unwrap_or(content))
}

fn plain(content: &InputContent) -> String {
    let text = content.text().to_string();
    let mut out = String::new();
    let mut start = 0;
    for span in content.tokens() {
        let range = span.range();
        out.push_str(&text[start..range.start]);
        out.push_str(&format!("@[{}]", span.token().id()));
        start = range.end;
    }
    out.push_str(&text[start..]);
    out
}

fn time(shot: &Value) -> String {
    if num(&shot["end"]) <= 0. {
        return String::new();
    }
    let stamp = |v: f32| format!("{}:{:04.1}", (v / 60.) as usize, v % 60.);
    format!("{}–{}", stamp(num(&shot["start"])), stamp(num(&shot["end"])))
}

pub(in crate::canvas) fn summary(script: &Value) -> String {
    let counts = [PEOPLE, SCENES, SHOTS]
        .map(|field| t_with(&format!("canvas.script.count.{field}"), &[("count", array(&script[field]).len().to_string())]));
    let mut lines =
        vec![string(&script["title"]).to_owned(), string(&script["style"]).to_owned(), String::new(), counts.join(" · "), String::new()];
    for (i, shot) in array(&script[SHOTS]).iter().enumerate() {
        let action = string(&shot["action"]);
        let body = if action.is_empty() { named(script, string(&shot["image"])) } else { action.to_owned() };
        lines.push(format!("{}. {}", i + 1, body));
        let notes = [time(shot), string(&shot["size"]).into(), string(&shot["camera"]).into(), string(&shot["light"]).into()];
        if !notes[0].is_empty() {
            lines.push(notes.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))
        }
    }
    lines.join("\n").trim().to_owned()
}

pub(super) fn conflicting_cells(old: &Value, current: &Value) -> String {
    if !super::changes::same_rows(old, current) {
        return summary(current);
    }
    let mut lines = vec![];
    for field in ["title", "style"] {
        if old[field] != current[field] {
            lines.push(format!("{} · {}", text(field), string(&current[field])));
        }
    }
    let name =
        |group, key: &Value| array(&current[group]).iter().find(|v| v["id"] == *key).map(|row| string(&row["name"])).unwrap_or_default();
    for group in [SHOTS, PEOPLE, SCENES] {
        for (i, row) in array(&current[group]).iter().enumerate() {
            for field in ["action", "image", "video", "dialogue", "size", "camera", "light", "name", "prompt", "seconds", "scene", PEOPLE] {
                if old[group][i][field] == row[field] {
                    continue;
                }
                let (label, value) = match field {
                    "seconds" => (t("common.duration"), format!("{} s", num(&row[field]))),
                    "scene" => (t("canvas.script.scenes"), name(SCENES, &row[field]).to_owned()),
                    PEOPLE => {
                        (t("canvas.script.characters"), array(&row[field]).iter().map(|k| name(PEOPLE, k)).collect::<Vec<_>>().join(", "))
                    }
                    "image" => (text("columns.image"), named(current, string(&row[field]))),
                    _ => (text(&format!("columns.{field}")), string(&row[field]).to_owned()),
                };
                lines.push(format!("{} {} · {label} · {value}", t(&format!("canvas.script.{group}")), i + 1));
            }
        }
    }
    if lines.is_empty() { summary(current) } else { lines.join("\n") }
}

/// 只有一个空镜头的脚本
pub(in crate::canvas) fn blank() -> Value {
    let mut script = json!({"title":"","style":"","characters":[],"scenes":[],"shots":[]});
    add(&mut script, SHOTS, 0);
    script
}

fn add(script: &mut Value, group: &str, index: usize) {
    let prefix = match group {
        SHOTS => "sh",
        PEOPLE => "ch",
        SCENES => "lo",
        _ => return,
    };
    let key = loop {
        let key = format!("{prefix}{}", new_key());
        if [SHOTS, PEOPLE, SCENES].iter().all(|&field| array(&script[field]).iter().all(|row| id(row) != key)) {
            break key;
        }
    };
    let Some(rows) = script[group].as_array_mut() else { return };
    if group == SHOTS {
        if rows.len() >= MAX_SHOTS || index > rows.len() {
            return;
        }
        let scene = index.checked_sub(1).map(|i| string(&rows[i]["scene"])).unwrap_or("");
        let row = json!({"id":key,"characters":[],"scene":scene,"seconds":5,"action":"","image":"","video":"","dialogue":""});
        rows.insert(index, row);
    } else if rows.len() < MAX_ELEMENTS {
        rows.push(json!({"id":key,"name":"","prompt":""}));
    }
}

fn remove(script: &mut Value, group: &str, index: usize) {
    let Some(rows) = script[group].as_array_mut() else { return };
    if index >= rows.len() || (group == SHOTS && rows.len() == 1) {
        return;
    }
    let removed = rows.remove(index);
    if group == SHOTS {
        return;
    }
    let previous = id(&removed);
    if let Some(shots) = script[SHOTS].as_array_mut() {
        for shot in shots {
            if shot["scene"] == previous {
                shot["scene"] = json!("");
            }
            if let Some(cast) = shot[PEOPLE].as_array_mut() {
                cast.retain(|n| n != previous)
            }
            shot["image"] = json!(string(&shot["image"]).replace(&format!("@[{previous}]"), string(&removed["name"])));
        }
    }
}

fn assign(script: &mut Value, row: usize, group: &str, value: &str) {
    if group == SCENES {
        let old = string(&script[SHOTS][row]["scene"]);
        let new = if value.is_empty() {
            array(&script[SCENES]).iter().find(|e| id(e) == old).map(|e| string(&e["name"])).unwrap_or_default().to_owned()
        } else {
            format!("@[{value}]")
        };
        if !old.is_empty() {
            let image = string(&script[SHOTS][row]["image"]).replace(&format!("@[{old}]"), &new);
            script[SHOTS][row]["image"] = json!(image);
        }
        script[SHOTS][row]["scene"] = json!(value);
    } else if let Some(cast) = script[SHOTS][row][PEOPLE].as_array_mut() {
        if cast.iter().any(|n| n == value) { cast.retain(|n| n != value) } else { cast.push(json!(value)) }
    }
}

impl Canvas {
    pub(in crate::canvas) fn script_video(&self, node: &Value) -> bool {
        node["kind"] == "script" && array(&node["inputs"]).iter().any(|i| self.watch_output(i).is_some())
    }

    pub(in crate::canvas) fn open_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.selected.len() != 1 {
            return;
        }
        let Some(node) = self.node(&self.selected[0]).filter(|node| node["script"].is_object() && !self.working(key(node))).cloned() else {
            return;
        };
        self.bind_editor(&node, window, cx);
        if self.inspector.active.as_ref().is_some_and(Edit::too_long) {
            return toast::error(cx, t("canvasText.tooLong"));
        }
        let Some(editor) = self.inspector.active.as_ref().map(|e| e.editor.entity_id()) else { return };
        self.pause_cut(cx);
        self.panel = None;
        let step = self.story_step(key(&node), &node["script"]);
        self.inspector.sheet = Some(Sheet {
            node: key(&node).to_owned(),
            editor,
            session: Arc::new(()),
            revision: 0,
            closing: false,
            step,
            cell: None,
            card: None,
            writer: None,
            folded: HashSet::new(),
            chosen: None,
            before: vec![],
            after: vec![],
            writing: None,
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// 分镜弹窗或批量生成面板是否打开
    pub(in crate::canvas) fn scripting(&self) -> bool {
        self.inspector.sheet.is_some() || self.inspector.batch.is_some()
    }

    pub(in crate::canvas) fn script_session(&self, id: EntityId, patch: &Value) -> Option<Arc<()>> {
        let sheet = self.inspector.sheet.as_ref()?;
        (sheet.editor == id
            && patch["key"] == sheet.node
            && patch["script"].is_object()
            && patch["expectScript"].is_object()
            && patch.as_object()?.len() == 3)
            .then(|| sheet.session.clone())
    }

    fn end_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.inspector.sheet else { return };
        if std::mem::take(&mut sheet.closing) {
            cx.notify();
            return;
        }
        if sheet.composing(cx) {
            return;
        }
        self.inspector.menu = None;
        self.focus.focus(window, cx);
        self.flush_inspector(cx);
        let Some(edit) = &self.inspector.active else { return };
        if !edit.keep() {
            self.inspector.sheet = None;
        } else if edit.saving > 0
            && !edit.dirty()
            && edit.save_error.is_none()
            && let Some(sheet) = &mut self.inspector.sheet
        {
            sheet.closing = true;
        }
        cx.notify();
    }

    fn edit_script(&mut self, cell: Option<(String, &'static str)>, cx: &mut Context<Self>, change: impl FnOnce(&mut Value)) {
        if self.read_only {
            return;
        }
        let Some(sheet) = &mut self.inspector.sheet else { return };
        let Some(edit) = self.inspector.active.as_mut().filter(|e| sheet.matches(e)) else { return };
        let doc = &mut edit.value["script"];
        let before = doc.clone();
        change(doc);
        if *doc == before {
            return;
        }
        sheet.closing = false;
        let joined =
            sheet.writing.as_ref().is_some_and(|(last, time)| Some(last) == cell.as_ref() && time.elapsed() < Duration::from_millis(800));
        if !joined {
            if sheet.before.len() >= 100 {
                sheet.before.remove(0);
            }
            sheet.before.push(before);
        }
        sheet.after.clear();
        sheet.writing = cell.map(|c| (c, Instant::now()));
        self.schedule_save(cx);
    }

    fn step_script(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.inspector.sheet else { return };
        let Some(edit) = self.inspector.active.as_mut().filter(|e| sheet.matches(e)) else { return };
        let (from, to) = if undo { (&mut sheet.before, &mut sheet.after) } else { (&mut sheet.after, &mut sheet.before) };
        if let Some(value) = from.pop() {
            to.push(std::mem::replace(&mut edit.value["script"], value));
            sheet.closing = false;
            sheet.writing = None;
            sheet.cell = None;
            self.focus.focus(window, cx);
            self.schedule_save(cx);
        }
    }

    fn bind_field(
        &self,
        (group, part, field): (&'static str, &str, &'static str),
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bound> {
        let sheet = self.inspector.sheet.as_ref().filter(|sheet| !sheet.closing && !self.read_only)?;
        let edit = self.inspector.active.as_ref().filter(|edit| sheet.matches(edit))?;
        let doc = &edit.value["script"];
        let value = read(doc, group, part, field)?;
        let content = rich(doc, field, &value);
        let state = cx.new(|cx| TextareaState::new(window, cx));
        state.update(cx, |state, cx| {
            state.set_value(content, window, cx);
            if focus {
                let end = state.value().len();
                state.set_selected_range(end..end, cx);
                state.focus(window, cx);
            }
        });
        cx.subscribe_in(&state, window, |this, source, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.field_changed(source, window, cx);
            }
        })
        .detach();
        Some(Bound { group, part: part.to_owned(), field, state, synced: value })
    }

    fn field_changed(&mut self, source: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        let value = plain(&source.read(cx).content());
        let Some(sheet) = &mut self.inspector.sheet else { return };
        let Some(bound) = sheet.fields_mut().find(|bound| bound.state == *source) else { return };
        if bound.synced == value {
            return;
        }
        bound.synced.clone_from(&value);
        let (group, part, field) = (bound.group, bound.part.clone(), bound.field);
        self.edit_script(Some((part.clone(), field)), cx, |doc| write(doc, group, &part, field, &value));
        if field == "image" {
            self.offer_reference(source, window, cx);
        }
    }

    /// 撤销或队友改动脚本后，已打开的输入框载入最新内容，对应的条目不存在时关闭
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(sheet), Some(edit)) = (&mut self.inspector.sheet, &self.inspector.active) else { return };
        let doc = &edit.value["script"];
        let gone = |bound: &Bound| read(doc, bound.group, &bound.part, bound.field).is_none();
        if sheet.cell.as_ref().is_some_and(gone) {
            sheet.cell = None;
        }
        if sheet.card.as_ref().is_some_and(|card| gone(&card.name)) {
            sheet.card = None;
        }
        if sheet.writer.as_ref().is_some_and(|writer| gone(&writer.image)) {
            sheet.writer = None;
        }
        for bound in sheet.fields_mut() {
            let value = read(doc, bound.group, &bound.part, bound.field).unwrap_or_default();
            if value == bound.synced || bound.state.read(cx).is_composing() {
                continue;
            }
            let content = rich(doc, bound.field, &value);
            bound.synced = value;
            bound.state.update(cx, |state, cx| state.set_value(content, window, cx));
        }
    }

    fn start_cell(&mut self, group: &'static str, part: &str, field: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bound) = self.bind_field((group, part, field), true, window, cx) else { return };
        let Some(sheet) = &mut self.inspector.sheet else { return };
        sheet.cell = Some(bound);
        sheet.writing = None;
        cx.notify();
    }

    fn add_script_row(&mut self, group: &'static str, below: Option<usize>, cx: &mut Context<Self>) -> Option<String> {
        let sheet = self.inspector.sheet.as_ref().filter(|sheet| !sheet.closing)?;
        let edit = self.inspector.active.as_ref().filter(|edit| sheet.matches(edit))?;
        let count = array(&edit.value["script"][group]).len();
        let index = below.map_or(count, |row| row + 1);
        if index > count || count >= if group == SHOTS { MAX_SHOTS } else { MAX_ELEMENTS } {
            return None;
        }
        self.edit_script(None, cx, |doc| add(doc, group, index));
        let edit = self.inspector.active.as_ref()?;
        edit.value["script"][group].get(index).map(|row| id(row).to_owned())
    }
}

impl Sheet {
    pub(super) fn complete_close(&mut self, edit: &Edit, failed: bool) -> bool {
        if !self.matches(edit) || !self.closing {
            return false;
        }
        if failed || edit.dirty() || edit.save_error.is_some() {
            self.closing = false;
            return false;
        }
        !edit.keep()
    }

    pub(super) fn reset_document(&mut self) {
        self.closing = false;
        self.revision = self.revision.wrapping_add(1);
        self.session = Arc::new(());
        self.before.clear();
        self.after.clear();
        self.writing = None;
        self.cell = None;
        self.card = None;
        self.writer = None;
    }

    pub(super) fn matches(&self, edit: &Edit) -> bool {
        self.editor == edit.editor.entity_id()
    }

    fn fields(&self) -> impl Iterator<Item = &Bound> {
        let card = self.card.iter().flat_map(|card| [&card.name, &card.prompt]);
        let writer = self.writer.iter().flat_map(|writer| [&writer.image, &writer.video]);
        self.cell.iter().chain(card).chain(writer)
    }

    fn fields_mut(&mut self) -> impl Iterator<Item = &mut Bound> {
        let card = self.card.iter_mut().flat_map(|card| [&mut card.name, &mut card.prompt]);
        let writer = self.writer.iter_mut().flat_map(|writer| [&mut writer.image, &mut writer.video]);
        self.cell.iter_mut().chain(card).chain(writer)
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.fields().any(|bound| bound.state.read(cx).is_composing())
    }

    pub(super) fn composing_text(&self, cx: &App) -> Option<SharedString> {
        self.fields().map(|bound| bound.state.read(cx)).find(|state| state.is_composing()).map(|state| state.value())
    }

    pub(super) fn reconcile(&mut self, previous: &Value, doc: &Value, (before, after): (&Value, &Value)) {
        if before != after {
            for stack in [&mut self.before, &mut self.after] {
                super::changes::update_history(stack, before, after, doc);
            }
        }
        if previous == doc {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        self.session = Arc::new(());
        self.closing = false;
        self.writing = None;
    }
}
