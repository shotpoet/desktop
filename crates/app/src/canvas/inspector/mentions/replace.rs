//! 点击提示词里的引用后替换它指向的素材。选用已有的输入时只改这一处引用，选用新素材时替换原来的输入，编号不变

use super::*;
use gpui_kit::component::input::InlineTokenClickEvent;
use std::time::Instant;

pub(in crate::canvas::inspector) struct Target {
    pub(super) range: std::ops::Range<usize>,
    pub(super) part: Value,
    pub(super) field: &'static str,
    pub(super) search: Entity<InputState>,
    _events: Subscription,
}

impl Target {
    pub(super) fn media(&self) -> &'static str {
        if self.field == "ref" { "image" } else { self.field }
    }

    /// 引用指向的输入在输入列表中的位置
    pub(super) fn input(&self, inputs: &[Value]) -> Option<usize> {
        prompt::position(inputs, self.field, self.part[self.field].as_u64()?)
    }
}

impl Canvas {
    pub(in crate::canvas) fn click_token(&mut self, event: &InlineTokenClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if presets::is_slot(event.token()) {
            return self.click_preset_slot(event, window, cx);
        }
        let Ok(part) = serde_json::from_str::<Value>(event.token().id().as_ref()) else { return };
        let Some(field) = ["ref", "video", "audio"].into_iter().find(|&field| part[field].is_u64()) else { return };
        let range = event.range();
        // 再次点击同一处引用时关闭面板，按下时可能已经因焦点离开而关闭
        let closed = self.inspector.closed_target.take();
        let open = self.inspector.mentions.replace.as_ref().is_some_and(|target| target.range == range);
        if open || closed.is_some_and(|(old, time)| old == range && time.elapsed() < Duration::from_millis(500)) {
            self.inspector.mentions = Picker::default();
            cx.notify();
            return;
        }
        let name = prompt::as_token(&part).label().trim_start_matches('@').to_owned();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t_with("composer.mention.replace", &[("name", name)])));
        let _events = cx.subscribe_in(&search, window, |this, input, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                let picker = &mut this.inspector.mentions;
                picker.attempt = Arc::default();
                picker.page = 0;
                picker.active = 0;
                this.load_prompt_images(cx);
                cx.notify();
            }
            InputEvent::Blur => {
                if let Some(target) = this.inspector.mentions.replace.as_ref().filter(|target| target.search == *input) {
                    this.inspector.closed_target = Some((target.range.clone(), Instant::now()));
                    this.inspector.mentions = Picker::default();
                    cx.notify();
                }
            }
            _ => {}
        });
        search.update(cx, |state, cx| state.focus(window, cx));
        self.inspector.mentions = Picker { replace: Some(Target { range, part, field, search, _events }), ..Picker::default() };
        if self.prompt_query(cx).is_none() {
            self.inspector.mentions = Picker::default();
            return;
        }
        self.open_prompt_picker(window, cx);
        self.load_prompt_images(cx);
        cx.notify();
    }

    /// 替换后的内容，以及只改这一处引用时的新引用
    fn replaced(&self, target: &Target, link: &Value, name: &str, cx: &App) -> Result<(Value, Option<Value>), String> {
        let edit = self.inspector.active.as_ref().ok_or_else(|| t("canvas.history.changed"))?;
        let refused = || t("canvas.wire.refused");
        let mut value = edit.value.clone();
        let inputs = array(&value["inputs"]).to_vec();
        let old = target.input(&inputs).ok_or_else(|| t("canvas.history.changed"))?;
        let index = |link: &Value| link["index"].as_u64().unwrap_or(0);
        if let Some(existing) = inputs.iter().position(|other| other["node"] == link["node"] && index(other) == index(link)) {
            let part = prompt::mention(&inputs, existing, name).filter(|part| part[target.field].is_u64()).ok_or_else(refused)?;
            return Ok((value, Some(part)));
        }
        if self.creates_cycle(string(&link["node"]), &edit.key) {
            return Err(t("canvas.wire.loop"));
        }
        let role = &inputs[old]["role"];
        let (source, result) = self.input_source(link).ok_or_else(|| t("canvas.run.blocked.source"))?;
        if !sources::matches_role(source, string(role), result) {
            return Err(refused());
        }
        let next = json!({"node":link["node"],"index":index(link),"role":role});
        if let Some(issue) = self.source_issue(std::slice::from_ref(&next), &[]) {
            return Err(issue);
        }
        // 原图上的标注随原图去掉
        let previous = self.input_source(&inputs[old]).map(|(_, output)| output["file"].clone()).filter(Value::is_string);
        if let Some(parts) = value["draft"]["prompt"].as_array_mut() {
            parts.retain(|part| !part["mark"].is_number() || previous.as_ref().is_none_or(|file| part["image"] != *file));
            for part in parts.iter_mut().filter(|part| part[target.field] == target.part[target.field]) {
                part["name"] = json!(name);
            }
        }
        value["inputs"][old] = next;
        self.normalize_draft(&mut value, cx);
        self.input_limit(&value, cx).map_or(Ok((value, None)), Err)
    }

    pub(super) fn replace_reference(&mut self, link: &Value, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = &self.inspector.mentions.replace else { return };
        let start = target.range.start;
        let (mut value, part) = match self.replaced(target, link, name, cx) {
            Ok(next) => next,
            Err(error) => return toast::error(cx, error),
        };
        let Some(edit) = &self.inspector.active else { return };
        let editor = edit.editor.clone();
        let spans = |editor: &Entity<TextareaState>, cx: &App| {
            editor.read(cx).tokens().iter().filter(|span| !presets::is_slot(span.token())).map(|span| span.range()).collect::<Vec<_>>()
        };
        let single = part.is_some();
        if let Some(part) = part {
            let content = editor.update(cx, |state, cx| {
                state.replace_range_with_token(target.range.clone(), prompt::as_token(&part), window, cx).ok()?;
                Some(prompt::parts(&state.content()))
            });
            let Some(content) = content else { return toast::error(cx, t("canvas.history.changed")) };
            value["draft"]["prompt"] = content;
        }
        // 光标停在替换后的引用之后
        let marks = |prompt: &Value, end: usize| {
            array(prompt).iter().filter(|part| part.is_object()).take(end).filter(|part| part["mark"].is_number()).count()
        };
        let order = spans(&editor, cx).iter().filter(|range| range.start < start).count();
        let removed = marks(&edit.value["draft"]["prompt"], order).saturating_sub(marks(&value["draft"]["prompt"], order));
        self.inspector.mentions = Picker::default();
        self.set_parameters(value, !single, false, window, cx);
        let caret = spans(&editor, cx).get(order - removed.min(order)).map(|range| range.end);
        editor.update(cx, |state, cx| {
            if let Some(end) = caret {
                state.set_selections(vec![(end..end, false)], cx);
            }
            state.focus(window, cx);
        });
        self.flush_inspector(cx);
    }
}
