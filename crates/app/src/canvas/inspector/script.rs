//! 脚本分镜表。表格与节点检查器共用编辑内容、保存队列和协作冲突处理

use super::*;
use crate::canvas::{
    layout::{key, num},
    surface::tool,
};
use crate::workspace::chrome;
use gpui_kit::component::input::{MoveDown, MoveUp};
use shotpoet_core::api::canvas::new_key;
use std::sync::Arc;
use std::time::Instant;

const SHOTS: &str = "shots";
const SCENES: &str = "scenes";
const PEOPLE: &str = "characters";
pub(super) const MAX_SHOTS: usize = 60;
pub(super) const MAX_ELEMENTS: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    group: &'static str,
    row: usize,
    field: &'static str,
}

enum CellInput {
    Text(Entity<TextareaState>),
    Seconds(Entity<InputState>),
}

pub(super) struct Sheet {
    node: String,
    editor: EntityId,
    session: Arc<()>,
    revision: usize,
    closing: bool,
    tab: &'static str,
    input: Option<(Cell, CellInput)>,
    before: Vec<Value>,
    after: Vec<Value>,
    writing: Option<(Cell, Instant)>,
    expansion: bool,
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
        if sheet.revision != self.revision || sheet.tab != self.group || !sheet.matches(edit) || canvas.read_only || sheet.closing {
            return None;
        }
        array(&edit.value["script"][self.group]).iter().position(|record| id(record) == self.key.as_ref())
    }
}

fn mentions(script: &Value, value: &str, save: bool) -> String {
    let elements = || array(&script[PEOPLE]).iter().chain(array(&script[SCENES]));
    let mut out = String::new();
    let mut rest = value;
    while let Some((start, tail)) = rest.split_once("@[") {
        let Some((token, end)) = tail.split_once(']') else { break };
        out.push_str(start);
        out.push_str("@[");
        let mapped = if save {
            if token.is_empty() || elements().any(|e| id(e) == token) { None } else { elements().find(|e| e["name"] == token).map(id) }
        } else {
            elements().find(|e| id(e) == token).map(|e| string(&e["name"])).filter(|name| {
                !name.is_empty()
                    && !name.contains(['[', ']'])
                    && elements().find(|e| e["name"] == *name).is_some_and(|e| id(e) == token)
                    && !elements().any(|e| id(e) == *name)
            })
        };
        out.push_str(mapped.unwrap_or(token));
        out.push(']');
        rest = end;
    }
    out.push_str(rest);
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
        let body = if action.is_empty() { mentions(script, string(&shot["image"]), false) } else { action.to_owned() };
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
                    _ => (text(&format!("columns.{field}")), Cell { group, row: i, field }.read(current)),
                };
                lines.push(format!("{} {} · {label} · {value}", t(&format!("canvas.script.{group}")), i + 1));
            }
        }
    }
    if lines.is_empty() { summary(current) } else { lines.join("\n") }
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
        self.inspector.sheet = Some(Sheet {
            node: key(&node).to_owned(),
            editor,
            session: Arc::new(()),
            revision: 0,
            closing: false,
            tab: SHOTS,
            input: None,
            before: vec![],
            after: vec![],
            writing: None,
            expansion: false,
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::canvas) fn expand_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_script(window, cx);
        if let Some(sheet) = &mut self.inspector.sheet {
            sheet.expansion = true;
        }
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

    fn edit_script(&mut self, cell: Option<Cell>, cx: &mut Context<Self>, change: impl FnOnce(&mut Value)) {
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
        let joined = sheet.writing.is_some_and(|(last, time)| Some(last) == cell && time.elapsed() < Duration::from_millis(800));
        if !joined {
            if sheet.before.len() >= 100 {
                sheet.before.remove(0);
            }
            sheet.before.push(before);
        }
        if cell.is_none() {
            sheet.input = None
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
            sheet.input = None;
            self.focus.focus(window, cx);
            self.schedule_save(cx);
        }
    }

    fn start_cell(&mut self, cell: Cell, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.inspector.sheet.as_mut().filter(|s| !s.closing && !self.read_only) else { return };
        let Some(edit) = self.inspector.active.as_ref().filter(|edit| sheet.matches(edit)) else { return };
        if !cell.group.is_empty() && (sheet.tab != cell.group || edit.value["script"][cell.group].get(cell.row).is_none()) {
            return;
        }
        let value = cell.read(&edit.value["script"]);
        let input = cx.new(|cx| TextareaState::new(window, cx));
        input.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.focus(window, cx);
        });
        sheet.input = Some((cell, CellInput::Text(input.clone())));
        sheet.closing = false;
        sheet.writing = None;
        cx.subscribe(&input, |this, field, event: &InputEvent, cx| {
            let Some((cell, CellInput::Text(bound))) = this.inspector.sheet.as_ref().and_then(|s| s.input.as_ref()) else { return };
            if *bound != field {
                return;
            }
            let cell = *cell;
            if matches!(event, InputEvent::Change) {
                let value = field.read(cx).value().to_string();
                this.edit_script(Some(cell), cx, |doc| {
                    let value = if cell.field == "image" { mentions(doc, &value, true) } else { value };
                    if cell.group.is_empty() {
                        doc[cell.field] = json!(value)
                    } else if let Some(record) = doc[cell.group].get_mut(cell.row).and_then(Value::as_object_mut) {
                        if value.is_empty() && matches!(cell.field, "size" | "camera" | "light") {
                            record.remove(cell.field);
                        } else {
                            record.insert(cell.field.to_owned(), json!(value));
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn start_seconds(&mut self, target: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = target.locate(self) else { return };
        let (Some(sheet), Some(edit)) = (&mut self.inspector.sheet, &self.inspector.active) else { return };
        let doc = &edit.value["script"];
        let cell = Cell { group: SHOTS, row, field: "seconds" };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(cell.read(doc))
                .validate(|s, _| s.len() <= 16 && s.chars().all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+')))
        });
        sheet.input = Some((cell, CellInput::Seconds(input.clone())));
        sheet.writing = None;
        cx.subscribe_in(&input, window, |this, source, event: &InputEvent, window, cx| {
            let Some(sheet) = &mut this.inspector.sheet else { return };
            let Some((cell, CellInput::Seconds(bound))) = &sheet.input else { return };
            if bound != source || source.read(cx).is_composing() {
                return;
            }
            match event {
                InputEvent::Change => {
                    let cell = *cell;
                    if let Ok(value) = source.read(cx).value().parse::<f64>() {
                        let seconds = value.round().clamp(2., 15.) as i64;
                        this.edit_script(Some(cell), cx, |doc| doc[SHOTS][cell.row]["seconds"] = json!(seconds));
                    }
                }
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    sheet.input = None;
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.focus.focus(window, cx);
                    }
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.notify();
    }

    fn step_seconds(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &self.inspector.sheet else { return };
        let Some((cell, CellInput::Seconds(input))) = &sheet.input else { return };
        if sheet.composing(cx) || self.read_only || !input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let Some(edit) = self.inspector.active.as_ref().filter(|e| sheet.matches(e)) else { return };
        let cell = *cell;
        let value = edit.value["script"][SHOTS][cell.row]["seconds"].as_i64().unwrap_or(5);
        let seconds = (value + delta).clamp(2, 15);
        input.update(cx, |state, cx| {
            state.set_value(seconds.to_string(), window, cx);
            state.select_all(window, cx);
        });
        self.edit_script(Some(cell), cx, |doc| doc[SHOTS][cell.row]["seconds"] = json!(seconds));
        cx.stop_propagation();
    }

    fn add_script_row(&mut self, group: &'static str, below: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.inspector.sheet.as_ref().filter(|s| s.tab == group && !s.closing) else { return };
        let Some(edit) = self.inspector.active.as_ref().filter(|edit| sheet.matches(edit)) else { return };
        let count = array(&edit.value["script"][group]).len();
        let index = below.map_or(count, |row| row + 1);
        if index > count || count >= if group == SHOTS { MAX_SHOTS } else { MAX_ELEMENTS } {
            return;
        }
        self.edit_script(None, cx, |doc| add(doc, group, index));
        self.start_cell(Cell { group, row: index, field: if group == SHOTS { "action" } else { "name" } }, window, cx);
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
        self.input = None;
    }

    pub(super) fn matches(&self, edit: &Edit) -> bool {
        self.editor == edit.editor.entity_id()
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.input.as_ref().is_some_and(|(_, field)| match field {
            CellInput::Text(input) => input.read(cx).is_composing(),
            CellInput::Seconds(input) => input.read(cx).is_composing(),
        })
    }

    pub(super) fn composing_text(&self, cx: &App) -> Option<SharedString> {
        let (_, CellInput::Text(input)) = self.input.as_ref()? else { return None };
        let input = input.read(cx);
        input.is_composing().then(|| input.value())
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
        if let Some((cell, input)) = self.input.take() {
            let mut next = cell;
            if !cell.group.is_empty() {
                let id = &previous[cell.group][cell.row]["id"];
                let Some(row) = array(&doc[cell.group]).iter().position(|r| id.is_string() && r["id"] == *id) else { return };
                next.row = row;
            }
            if cell.read(previous) == next.read(doc) {
                self.input = Some((next, input));
            }
        }
    }
}

impl Cell {
    fn read(self, doc: &Value) -> String {
        if self.field == "seconds" {
            return doc[self.group][self.row][self.field].as_i64().unwrap_or(5).to_string();
        }
        let value = string(if self.group.is_empty() { &doc[self.field] } else { &doc[self.group][self.row][self.field] });
        if self.field == "image" { mentions(doc, value, false) } else { value.to_owned() }
    }

    fn render(self, doc: &Value, sheet: &Sheet, target: Option<&Row>, w: f32, cx: &Context<Canvas>) -> Div {
        let p = cx.theme();
        let h = if self.group.is_empty() { 48. } else { 86. };
        let block = div().w(px(w)).h(px(h)).flex_none().p(px(3.));
        if let Some((_, CellInput::Text(input))) = sheet.input.as_ref().filter(|(cell, _)| *cell == self) {
            return block.child(Textarea::new(input).h(px(h - 6.)));
        }
        let value = self.read(doc);
        let target = target.cloned();
        block.child(
            div()
                .id(SharedString::from(format!("script-{}-{}-{}", self.group, self.row, self.field)))
                .size_full()
                .p(px(6.))
                .rounded(px(7.))
                .t_small()
                .overflow_hidden()
                .cursor_text()
                .hover(|d| d.bg(p.surface_hover))
                .child(value)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let mut cell = self;
                    if let Some(target) = &target {
                        let Some(index) = target.locate(this) else { return };
                        cell.row = index;
                    }
                    this.start_cell(cell, window, cx);
                })),
        )
    }
}

fn tags(doc: &Value, row: usize, target: &Row, group: &'static str, w: f32, cx: &Context<Canvas>) -> Div {
    let p = cx.theme();
    let shot = &doc[SHOTS][row];
    let mut list = div().id((group, row)).w_full().h_full().overflow_y_scroll().h_flex().items_start().flex_wrap().gap(px(4.));
    let none = (group == SCENES).then(|| json!({"id":"","name":text("noScene")}));
    for entry in none.iter().chain(array(&doc[group])) {
        let target = target.clone();
        let value = id(entry).to_owned();
        let label = string(&entry["name"]);
        let on = if group == SCENES { string(&shot["scene"]) == value } else { array(&shot[PEOPLE]).contains(&entry["id"]) };
        list = list.child(
            div()
                .id(SharedString::from(format!("script-option-{value}-{on}")))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(7.))
                .t_caption()
                .cursor_pointer()
                .bg(if on { p.alpha2 } else { p.alpha1 })
                .text_color(if on { p.accent } else { p.secondary })
                .child(if label.is_empty() { value.clone() } else { label.to_owned() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(row) = target.locate(this) else { return };
                    this.edit_script(None, cx, |doc| {
                        if (value.is_empty() && group == SCENES || array(&doc[group]).iter().any(|e| id(e) == value))
                            && (group != PEOPLE || array(&doc[SHOTS][row][PEOPLE]).iter().any(|n| n == &value) == on)
                        {
                            assign(doc, row, group, &value);
                        }
                    });
                })),
        );
    }
    div().p(px(6.)).w(px(w)).h(px(86.)).flex_none().child(list)
}

fn row_tools(target: &Row, i: usize, n: usize, cx: &Context<Canvas>) -> Div {
    let group = target.group;
    let mut row = div().h_flex().items_center().flex_none().w(px(if group == SHOTS { 144. } else { 48. }));
    for (action, icon, label, enabled) in [
        ("up", "chevron-up", "composer.script.moveUp", group == SHOTS && i > 0),
        ("down", "chevron-down", "composer.script.moveDown", group == SHOTS && i + 1 < n),
        ("insert", "plus", "composer.script.insertBelow", group == SHOTS && n < MAX_SHOTS),
        ("delete", "delete", "common.delete", group != SHOTS || n > 1),
    ] {
        if enabled {
            let target = target.clone();
            row = row.child(tool((action, i), icon, label, false, cx.theme()).on_click(cx.listener(move |this, _, window, cx| {
                let Some(i) = target.locate(this) else { return };
                if action == "insert" {
                    this.add_script_row(group, Some(i), window, cx);
                } else {
                    this.edit_script(None, cx, |doc| {
                        if action == "delete" {
                            remove(doc, group, i)
                        } else if let Some(shots) = doc[SHOTS].as_array_mut()
                            && let Some(next) = i.checked_add_signed(if action == "up" { -1 } else { 1 })
                            && next < shots.len()
                        {
                            shots.swap(i, next)
                        }
                    });
                }
            })));
        }
    }
    row
}

fn seconds_field(sheet: &Sheet, record: &Value, target: &Row, i: usize, w: f32, cx: &Context<Canvas>) -> Div {
    let p = cx.theme();
    let seconds = record["seconds"].as_i64().unwrap_or(5);
    let adjust = |op: &'static str, icon: &str, delta: i64| {
        let target = target.clone();
        tool((op, i), icon, "common.duration", false, p).on_click(cx.listener(move |this, _, window, cx| {
            let Some(row) = target.locate(this) else { return };
            this.focus.focus(window, cx);
            this.edit_script(None, cx, |doc| {
                let value = doc[SHOTS][row]["seconds"].as_i64().unwrap_or(5);
                doc[SHOTS][row]["seconds"] = json!((value + delta).clamp(2, 15));
            });
        }))
    };
    let value = if let Some((_, CellInput::Seconds(input))) = sheet.input.as_ref().filter(|(cell, _)| cell.row == i) {
        field::inline(input, w - 68., cx)
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| this.step_seconds(1, window, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| this.step_seconds(-1, window, cx)))
            .into_any_element()
    } else {
        let target = target.clone();
        div()
            .id(("script-seconds", i))
            .flex_1()
            .text_center()
            .t_small()
            .py(px(6.))
            .rounded(px(7.))
            .cursor_text()
            .hover(|d| d.bg(p.surface_hover))
            .child(format!("{seconds} s"))
            .on_click(cx.listener(move |this, _, window, cx| this.start_seconds(&target, window, cx)))
            .into_any_element()
    };
    div().w(px(w)).flex_none().h_flex().items_center().child(adjust("shorter", "minus", -1)).child(value).child(adjust("longer", "plus", 1))
}

fn table(sheet: &Sheet, doc: &Value, cx: &Context<Canvas>) -> impl IntoElement {
    let p = cx.theme();
    let group = sheet.tab;
    let values = array(&doc[group]);
    let watched = values.iter().any(|v| num(&v["end"]) > 0. || ["size", "camera", "light"].iter().any(|k| !string(&v[*k]).is_empty()));
    let mut columns = vec![("#", 48.)];
    if group == SHOTS {
        columns.push(("seconds", 110.));
        if watched {
            columns.push(("source", 130.))
        }
        columns.extend([(SCENES, 139.), (PEOPLE, 152.), ("action", 193.)]);
        if watched {
            columns.extend([("size", 110.), ("camera", 150.), ("light", 150.)])
        }
        columns.extend([("image", 306.), ("video", 260.), ("dialogue", 212.)]);
    } else {
        columns.extend([("name", 202.), ("prompt", 582.), (SHOTS, 96.)]);
    }
    let width = columns.iter().map(|(_, w)| *w).sum::<f32>() + if group == SHOTS { 144. } else { 48. };
    let mut header = div().h_flex().w(px(width)).flex_none().border_b_1().border_color(p.border).bg(p.surface);
    for &(field, w) in &columns {
        let name = match field {
            "#" => "#".to_owned(),
            "seconds" => t("common.duration"),
            PEOPLE | SCENES | SHOTS => t(&format!("canvas.script.{field}")),
            _ => text(&format!("columns.{field}")),
        };
        header = header.child(div().w(px(w)).p(px(8.)).t_caption().text_color(p.secondary).child(name));
    }
    let mut rows = div().id(group).w(px(width)).v_flex().min_h_0().overflow_y_scroll();
    for (i, record) in values.iter().enumerate() {
        let target = Row { group, key: id(record).to_owned().into(), revision: sheet.revision };
        let mut row =
            div().id((target.key.clone(), target.revision)).h_flex().items_center().flex_none().border_b_1().border_color(p.border);
        for &(field, w) in &columns {
            let cell = match field {
                SCENES | PEOPLE => tags(doc, i, &target, field, w, cx),
                "#" | "source" | SHOTS => {
                    let title = match field {
                        "#" => format!("{:02}", i + 1),
                        "source" => time(record),
                        _ => array(&doc[SHOTS])
                            .iter()
                            .filter(|shot| shot["scene"] == record["id"] || array(&shot[PEOPLE]).contains(&record["id"]))
                            .count()
                            .to_string(),
                    };
                    div().w(px(w)).flex_none().p(px(8.)).t_caption().text_color(p.secondary).child(title)
                }
                "seconds" => seconds_field(sheet, record, &target, i, w, cx),
                _ => Cell { group, row: i, field }.render(doc, sheet, Some(&target), w, cx),
            };
            row = row.child(cell);
        }
        rows = rows.child(row.child(row_tools(&target, i, values.len(), cx)));
    }
    div()
        .id("script-columns")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_x_scroll()
        .child(div().w(px(width)).h_full().v_flex().child(header).child(rows))
}

impl Canvas {
    pub(in crate::canvas) fn script_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let node = self.inspector.sheet.as_ref()?.node.clone();
        let Some(node) = self.node(&node).filter(|n| !self.read_only && n["script"].is_object()).cloned() else {
            self.inspector.sheet = None;
            return None;
        };
        if self.inspector.active.as_ref().is_none_or(|edit| !edit.matches(&node) || !self.inspector.sheet.as_ref().unwrap().matches(edit)) {
            self.inspector.sheet = None;
            self.inspector.menu = None;
            return None;
        }
        self.bind_editor(&node, window, cx);
        let sheet = self.inspector.sheet.as_ref()?;
        let edit = self.inspector.active.as_ref()?;
        let doc = &edit.value["script"];
        let p = cx.theme();
        let mut header = div()
            .h_flex()
            .items_center()
            .h(px(chrome::TITLE_BAR))
            .px(px(12.))
            .gap(px(8.))
            .flex_none()
            .child(chrome::traffic_lights())
            .child(div().t_body_strong().child(text("editShots")));
        for undo in [true, false] {
            let (glyph, label, disabled) = if undo {
                ("undo", "canvas.history.undo", sheet.before.is_empty())
            } else {
                ("redo", "canvas.history.redo", sheet.after.is_empty())
            };
            header = header.child(
                tool(glyph, glyph, label, false, p)
                    .when(disabled, |d| d.opacity(0.36))
                    .when(!disabled, |d| d.on_click(cx.listener(move |this, _, window, cx| this.step_script(undo, window, cx)))),
            );
        }
        header = header.child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag));
        if edit.saving > 0 {
            let status = if sheet.closing { "canvasDocument.closing" } else { "canvasDocument.saving" };
            header = header.child(div().t_small().text_color(p.secondary).child(t(status)));
        }
        if self.owner() && !sheet.closing {
            header = header.child(
                button::outline("script-expand", t("canvas.script.expand")).small().disabled(edit.save_error.is_some()).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.flush_inspector(cx);
                        if let Some(sheet) = &mut this.inspector.sheet {
                            sheet.input = None;
                            sheet.expansion = !sheet.expansion;
                            cx.notify();
                        }
                    }),
                ),
            );
        }
        header = if sheet.closing {
            header.child(button::outline("cancel-close-script", t("canvasDocument.keepOpen")).small().on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(sheet) = &mut this.inspector.sheet {
                        sheet.closing = false;
                        cx.notify();
                    }
                },
            )))
        } else {
            header.child(
                tool("close-script", "close", "common.close", false, p)
                    .on_click(cx.listener(|this, _, window, cx| this.end_script(window, cx))),
            )
        }
        .child(chrome::window_controls());
        let mut actions =
            div().h_flex().items_center().flex_wrap().gap(px(7.)).px(px(12.)).py(px(8.)).flex_none().border_b_1().border_color(p.border);
        for group in [SHOTS, PEOPLE, SCENES] {
            let label = format!("{} {}", t(&format!("canvas.script.{group}")), array(&doc[group]).len());
            actions = actions.child(
                div()
                    .id(SharedString::from(format!("script-tab-{group}")))
                    .p(px(8.))
                    .t_small()
                    .rounded(px(9.))
                    .cursor_pointer()
                    .when(sheet.tab == group, |d| d.bg(p.alpha2).text_color(p.accent))
                    .hover(|d| d.bg(p.surface_hover))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        if let Some(sheet) = &mut this.inspector.sheet {
                            sheet.tab = group;
                            sheet.closing = false;
                            sheet.input = None;
                            cx.notify();
                        }
                    })),
            );
        }
        for (field, w) in [("title", 196.), ("style", 304.)] {
            actions = actions
                .child(div().t_caption().text_color(p.secondary).child(text(field)))
                .child(Cell { field, group: "", row: 0 }.render(doc, sheet, None, w, cx).rounded(px(8.)).bg(p.alpha1));
        }
        let group = sheet.tab;
        let count = array(&doc[group]).len();
        let add = match group {
            PEOPLE => "addCharacter",
            SCENES => "addScene",
            _ => "addShot",
        };
        actions = actions.child(
            button::outline("add-script-row", text(add))
                .small()
                .icon("plus")
                .disabled(count >= if group == SHOTS { MAX_SHOTS } else { MAX_ELEMENTS })
                .on_click(cx.listener(move |this, _, window, cx| this.add_script_row(group, None, window, cx))),
        );
        let mut body = div().size_full().v_flex().bg(p.surface).text_color(p.primary).track_focus(&self.focus).child(header).child(actions);
        if edit.waiting() {
            body = body.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(10.))
                    .flex_none()
                    .bg(p.background)
                    .child(div().t_small().text_color(p.warning).child(t("canvasInspector.retrying")))
                    .child(
                        button::outline("discard-edits", t("canvas.composer.discard"))
                            .small()
                            .disabled(self.busy || self.loading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.inspector.active.as_ref().is_some_and(Edit::waiting) {
                                    this.resolve_edit(false, window, cx);
                                }
                            })),
                    ),
            )
        } else if edit.save_error.is_some() {
            body = body.child(self.conflict(edit, cx))
        }
        let mut content = div().flex_1().min_h_0().h_flex().child(div().h_full().min_w_0().flex_1().v_flex().child(table(sheet, doc, cx)));
        if sheet.expansion && self.owner() {
            content = content.child(
                div()
                    .id("script-parts")
                    .w(px(306.))
                    .flex_none()
                    .h_full()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .border_l_1()
                    .border_color(p.border)
                    .child(self.script_expansion(doc, edit, cx)),
            );
        }
        let popup = self.inspector_popup(window, cx);
        Some(
            body.child(content)
                .children(popup)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let key = &event.keystroke;
                    if this.inspector.sheet.as_ref().is_some_and(|sheet| sheet.composing(cx)) {
                        return;
                    }
                    if key.key == "escape" {
                        if let Some(sheet) = &mut this.inspector.sheet
                            && !sheet.closing
                            && sheet.input.take().is_some()
                        {
                            this.focus.focus(window, cx);
                            cx.notify();
                        } else {
                            this.end_script(window, cx)
                        }
                    } else if key.key == "z" && (key.modifiers.platform || key.modifiers.control) && !key.modifiers.alt {
                        this.step_script(!key.modifiers.shift, window, cx);
                    } else {
                        return;
                    }
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }
}
