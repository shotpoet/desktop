//! 普通图片、视频与标注共用提示词优化。请求只传文字，编号用于把原来的引用放回优化结果

use super::*;
use crate::canvas::{
    layout::{key, output},
    media::Scope,
};
use crate::i18n::translate_server;
use regex::Regex;
use shotpoet_core::api::Error;
use std::sync::LazyLock;

#[derive(Default)]
pub(super) struct Enhancement {
    available: Option<bool>,
    pending: Option<EntityId>,
    applied: Option<(Prompt, Value)>,
}

#[derive(Clone, PartialEq)]
pub(in crate::canvas) struct Prompt {
    pub id: EntityId,
    pub node: String,
    pub parts: Value,
    pub draft: Value,
    pub inputs: Value,
}

fn slot(part: &Value) -> Option<String> {
    for (key, name) in [("mark", ""), ("ref", "image "), ("video", "video "), ("audio", "audio "), ("text", "text ")] {
        if let Some(n) = part[key].as_u64() {
            return Some(format!("[{name}{n}]"));
        }
    }
    None
}

fn stamp(node: &Value) -> Value {
    json!([node["kind"], version_key(node), output(node)["id"], node["draft"], node["inputs"]])
}

impl Prompt {
    fn valid(&self, canvas: &Canvas, expected: &Value, snapshot: &crate::canvas::Snapshot) -> bool {
        canvas.media_source(snapshot, &self.node).is_some_and(|node| {
            stamp(node) == *expected
                || (node["kind"] == "draft" && expected[0] == "draft" && node["draft"] == self.draft && node["inputs"] == self.inputs)
        })
    }

    fn has_text(&self) -> bool {
        array(&self.parts).iter().any(|p| p.as_str().is_some_and(|s| !s.trim().is_empty()))
    }

    fn body(&self) -> Option<Value> {
        let parts = array(&self.parts);
        if !self.has_text() {
            return None;
        }
        let mut text = String::new();
        for (i, part) in parts.iter().enumerate() {
            if let Some(string) = part.as_str() {
                text.push_str(string);
            } else {
                if i > 0 && parts[i - 1].is_string() && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(&slot(part)?);
                if parts.get(i + 1).and_then(Value::as_str).is_some_and(|s| !s.starts_with(char::is_whitespace)) {
                    text.push(' ');
                }
            }
        }
        let count = params::counts(&self.inputs);
        let d = &self.draft;
        Some(
            json!({"kind":d["kind"],"model":d["model"],"ratio":d["ratio"],"prompt":text.trim(),"references":count.references + u32::from(count.end_frame)}),
        )
    }

    // 标注必须一一对应，附加的素材与文本引用可以多次出现
    fn restore(&self, result: &str) -> Option<Value> {
        static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(?:(?:image|video|audio|text) )?[0-9]+\]").unwrap());
        let slots: HashMap<_, _> = array(&self.parts).iter().filter_map(|v| Some((slot(v)?, v))).collect();
        let mut used = HashSet::new();
        let mut cursor = 0;
        let mut parts = vec![];
        for tag in TAG.find_iter(result) {
            let token = tag.as_str();
            let part = slots.get(token)?;
            if !used.insert(token) && part["mark"].is_number() {
                return None;
            }
            if cursor < tag.start() {
                parts.push(json!(&result[cursor..tag.start()]));
            }
            parts.push((*part).clone());
            cursor = tag.end();
        }
        if cursor < result.len() {
            parts.push(json!(&result[cursor..]));
        }
        (used.len() == slots.len() && parts.iter().any(|p| p.as_str().is_some_and(|s| !s.trim().is_empty()))).then_some(Value::Array(parts))
    }
}

impl Canvas {
    pub(in crate::canvas) fn enhancing(&self, field: EntityId) -> bool {
        self.inspector.enhance.pending == Some(field)
    }

    pub(super) fn load_enhancement(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.inspector.enhance.available.is_some() {
            return;
        }
        self.inspector.enhance.available = Some(false);
        let scope = Scope::new(self, cx);
        cx.spawn(async move |this, cx| {
            let client = scope.client.clone();
            let available = shotpoet_core::spawn(async move { client.enhancement_available().await }).await;
            let _ = this.update(cx, |this, cx| {
                if scope.current(this, cx) {
                    this.inspector.enhance.available = Some(matches!(available, Ok(Ok(true))));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn editable_prompt(&self, cx: &App) -> Option<Prompt> {
        if !self.owner() || self.failed || self.closing {
            return None;
        }
        if self.studio.active() {
            return self.marked_prompt(cx);
        }
        let edit = self.inspector.active.as_ref()?;
        let node = self.node(&edit.key)?;
        let draft = &edit.value["draft"];
        if self.selected.len() != 1
            || self.selected.first()? != &edit.key
            || !edit.matches(node)
            || self.in_run(key(node))
            || edit.save_error.is_some()
            || edit.composing(cx)
            || running(node)
            || !matches!(string(&draft["kind"]), "image" | "video")
            || draft["videoEdit"].is_object()
            || draft["audio"].is_object()
        {
            return None;
        }
        Some(Prompt {
            id: edit.editor.entity_id(),
            node: edit.key.clone(),
            parts: prompt::parts(&edit.editor.read(cx).content()),
            inputs: edit.value["inputs"].clone(),
            draft: draft.clone(),
        })
    }

    pub(in crate::canvas) fn enhancement_controls(&self, cx: &Context<Self>) -> Option<Div> {
        let state = &self.inspector.enhance;
        if !self.owner() || state.available != Some(true) {
            return None;
        }
        let input = self.editable_prompt(cx)?;
        let undo = state.applied.as_ref().is_some_and(|(previous, _)| previous == &input);
        let waiting = state.pending == Some(input.id);
        let disabled = state.pending.is_some() || !input.has_text();
        let button = button::outline("canvas-optimize", t(if waiting { "composer.enhance.running" } else { "composer.enhance.button" }))
            .small()
            .disabled(disabled)
            .icon("enhance")
            .on_click(cx.listener(|s, _, w, cx| s.optimize_prompt(false, w, cx)));
        Some(
            div()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .when(undo, |d| {
                    d.child(
                        crate::canvas::tool("canvas-unoptimize", "undo", "composer.undoEnhancement", false, cx.theme())
                            .on_click(cx.listener(|s, _, w, cx| s.optimize_prompt(true, w, cx))),
                    )
                })
                .child(button),
        )
    }

    /// 提示词优化按钮的状态：能否撤销、是否正在优化、是否不可用。站点没有提供优化时为空
    pub(super) fn enhancement_state(&self, cx: &App) -> Option<(bool, bool, bool)> {
        let state = &self.inspector.enhance;
        if !self.owner() || state.available != Some(true) {
            return None;
        }
        let input = self.editable_prompt(cx)?;
        let undo = state.applied.as_ref().is_some_and(|(previous, _)| previous == &input);
        Some((undo, state.pending == Some(input.id), state.pending.is_some() || !input.has_text()))
    }

    fn apply_prompt(&mut self, previous: Prompt, parts: Value, record: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let enhanced = record.is_some();
        if self.studio.active() {
            self.apply_marked_prompt(parts, record, window, cx);
        } else if let Some(edit) = &mut self.inspector.active {
            edit.value["draft"]["prompt"] = parts;
            edit.editor.update(cx, |input, cx| input.set_value(display_prompt(&edit.value), window, cx));
            self.set_enhancement(record);
            self.sync_hints(cx);
            self.schedule_save(cx);
        }
        self.inspector.enhance.applied = self.editable_prompt(cx).filter(|_| enhanced).map(|after| (after, previous.parts));
        cx.notify();
    }

    pub(super) fn optimize_prompt(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.inspector.enhance;
        if state.available != Some(true) || state.pending.is_some() {
            return;
        }
        let Some(input) = self.editable_prompt(cx) else { return };
        if undo {
            if let Some((expected, before)) = &state.applied
                && expected == &input
            {
                self.apply_prompt(input, before.clone(), None, window, cx);
            }
            return;
        }
        let Some(body) = input.body() else { return };
        let scope = Scope::new(self, cx);
        let Some(node) = self.node(&input.node) else { return };
        let pinned = stamp(node);
        let epoch = self.access_epoch;
        self.inspector.enhance.pending = Some(input.id);
        self.mark_enhancing(Some(input.id), cx);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let before = scope.clone();
            let review = shotpoet_core::spawn(async move {
                before.profile().await?;
                before.snapshot().await
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let current = this.update_in(cx, |this, _, cx| {
                if epoch != this.access_epoch {
                    return false;
                }
                let review = this.check_media_access(review, cx);
                let ready = review.as_ref().is_ok_and(|snapshot| input.valid(this, &pinned, snapshot));
                if ready && scope.current(this, cx) && this.editable_prompt(cx).as_ref() == Some(&input) {
                    return true;
                }
                this.inspector.enhance.pending = None;
                this.mark_enhancing(None, cx);
                if matches!(review, Err(Error::Unauthorized)) {
                    this.store.update(cx, |_, cx| cx.emit(crate::store::SessionExpired));
                } else if !ready && !this.denied {
                    toast::error(cx, t("canvas.history.changed"));
                    this.load(true, cx);
                }
                cx.notify();
                false
            });
            if !matches!(current, Ok(true)) {
                return;
            }
            let send = scope.clone();
            let result = shotpoet_core::spawn(async move {
                let reply = send.client.post::<_, Value>("/api/prompt/enhance", &body).await?;
                Ok((reply, send.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update_in(cx, |this, window, cx| {
                if epoch != this.access_epoch || this.inspector.enhance.pending != Some(input.id) {
                    return;
                }
                this.inspector.enhance.pending = None;
                this.mark_enhancing(None, cx);
                cx.notify();
                if !scope.current(this, cx) {
                    return;
                }
                let result = result.and_then(|(reply, snapshot)| {
                    let live = this.check_media_access(snapshot, cx)?;
                    if !input.valid(this, &pinned, &live) {
                        this.load(true, cx);
                        return Err(Error::Server(t("canvas.history.changed")));
                    }
                    Ok(reply)
                });
                if matches!(result, Err(Error::Unauthorized)) {
                    if !this.denied {
                        this.deny_access(cx);
                    }
                    this.store.update(cx, |_, cx| cx.emit(crate::store::SessionExpired));
                    return;
                }
                if matches!(result, Err(Error::WorkspaceGone)) {
                    this.deny_access(cx);
                    return;
                }
                if this.editable_prompt(cx).as_ref() != Some(&input) {
                    return;
                }
                match result {
                    Ok(reply) => {
                        let Some(parts) = input.restore(string(&reply["prompt"])) else {
                            return toast::error(cx, t("composer.enhance.failed"));
                        };
                        this.apply_prompt(input, parts, Some(key(&reply).to_owned()), window, cx);
                    }
                    Err(error) if !error.to_string().is_empty() => toast::error(cx, translate_server(&error.to_string())),
                    Err(_) => toast::error(cx, t("composer.enhance.failed")),
                }
            });
        })
        .detach();
    }
}
