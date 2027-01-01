//! 配音音色与角色库共用选择器。角色只提供配音参数，台词和输入连线留在当前节点

mod sample;

use super::*;
use crate::canvas::media::Scope;
use crate::i18n::Language;
use crate::stages::storyboard::kit::progress_ring;
use crate::store::{SessionExpired, assets::thumb};
use crate::ui::{popup, tooltip};
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};
use shotpoet_core::api::Error;

pub(in crate::canvas::inspector) struct Voices {
    target: Bounds<Pixels>,
    editor: EntityId,
    account: Option<Scope>,
    model: Value,
    spec: Value,
    query: Entity<InputState>,
    scroll: ScrollHandle,
    active: usize,
    roles: Vec<Entry>,
    builtin: Vec<Entry>,
    request: Option<Task<()>>,
    checking: bool,
    failed: bool,
    sample: Option<sample::Sample>,
}

#[derive(Clone, PartialEq)]
struct Character {
    id: String,
    model: Value,
    spec: Value,
    cover: Option<String>,
}

#[derive(Clone, PartialEq)]
struct Entry {
    voice: String,
    label: String,
    note: String,
    search: String,
    role: Option<Character>,
}

fn language_name(code: &str) -> String {
    if code.is_empty() {
        return String::new();
    }
    let key = format!("canvasVoiceLanguages.{code}");
    let name = t(&key);
    if name == key { code.into() } else { name }
}

fn speed_range(model: &Value) -> Option<(f64, f64)> {
    let min = model["speed"]["min"].as_f64()?;
    let max = model["speed"]["max"].as_f64()?;
    (min > 0. && max >= min).then_some((min, max))
}

pub(in crate::canvas::inspector) fn speeds(model: &Value, current: f64) -> Vec<(String, Value)> {
    let Some((min, max)) = speed_range(model) else { return vec![] };
    let mut values: Vec<_> = (0..=200).map(|n| n as f64 / 20.).filter(|n| (min..=max).contains(n)).collect();
    for v in [min, max, current] {
        if (min..=max).contains(&v) && !values.contains(&v) {
            values.push(v);
        }
    }
    values.sort_by(f64::total_cmp);
    values.into_iter().map(|v| (format!("{v}×"), json!(v))).collect()
}

pub(super) fn fit(draft: &mut Value, model: &Value) {
    let spec = &mut draft["audio"];
    if let Some(voice) = choose(array(&model["voices"]), "id", &spec["voice"]) {
        spec["voice"] = voice["id"].clone();
    } else {
        remove(spec, "voice");
    }
    if let (Some(speed), Some((min, max))) = (spec["speed"].as_f64(), speed_range(model)) {
        spec["speed"] = json!(speed.clamp(min, max));
    } else {
        remove(spec, "speed");
    }
    if model["style"] != true {
        remove(spec, "style");
    }
}

impl Entry {
    fn matches_query(&self, query: &str) -> bool {
        query.split_whitespace().all(|word| self.search.contains(word))
    }

    fn builtin(voice: &Value) -> Option<Self> {
        let id = voice["id"].as_str()?.to_owned();
        let label = voice["name"].as_str()?.to_owned();
        let lang = string(&voice["language"]);
        let gender = match string(&voice["gender"]) {
            "male" => t("canvas.audio.male"),
            "female" => t("canvas.audio.female"),
            _ => String::new(),
        };
        let note = [language_name(lang), gender].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let search = format!("{label} {note} {lang}").to_lowercase();
        Some(Self { voice: id, label, note, search, role: None })
    }

    fn role(person: &Value, models: &[Value]) -> Option<Self> {
        let label = person["name"].as_str()?.to_owned();
        let preset = &person["voice"];
        let model = models.iter().find(|m| m["operation"] == "speech" && m["id"] == preset["model"])?;
        let raw = &preset["spec"];
        let voices = array(&model["voices"]);
        let voice = if raw["voice"].is_null() { voices.first()? } else { voices.iter().find(|v| v["id"] == raw["voice"])? };
        let entry = Self::builtin(voice)?;
        let mut spec = json!({"operation":"speech","voice":entry.voice});
        if model["style"] == true
            && let Some(style) = raw["style"].as_str().filter(|v| !v.is_empty())
        {
            spec["style"] = json!(style);
        }
        if let Some((min, max)) = speed_range(model)
            && let Some(rate) = raw["speed"].as_f64()
        {
            spec["speed"] = json!(rate.clamp(min, max));
        }
        let cover = array(&person["looks"]).iter().find_map(|look| {
            let file = &look["media"]["file"];
            file["image"].as_str().or_else(|| file["file"].as_str()).filter(|url| url.starts_with("/api/files/")).map(|url| thumb(url, 240))
        });
        let role = Character { id: person["key"].as_str()?.to_owned(), model: model["id"].clone(), spec, cover };
        let note = format!("{} · {}", entry.label, string(&model["name"]));
        let search = format!("{label} {note} {}", entry.search).to_lowercase();
        Some(Self { label, note, voice: entry.voice, search, role: Some(role) })
    }

    fn selected(&self, picker: &Voices) -> bool {
        let current = &picker.spec;
        current["voice"] == self.voice
            && self.role.as_ref().is_none_or(|role| {
                role.model == picker.model
                    && string(&role.spec["style"]) == string(&current["style"])
                    && role.spec["speed"].as_f64().unwrap_or(1.) == current["speed"].as_f64().unwrap_or(1.)
            })
    }
}

impl Voices {
    fn matches(&self, canvas: &Canvas, cx: &App) -> bool {
        let Some(edit) = &canvas.inspector.active else { return false };
        let draft = &edit.value["draft"];
        !canvas.read_only
            && !canvas.denied
            && !canvas.closing
            && !canvas.in_run(&edit.key)
            && canvas.selected.len() == 1
            && canvas.selected[0] == edit.key
            && edit.editor.entity_id() == self.editor
            && edit.save_error.is_none()
            && draft["model"] == self.model
            && draft["audio"] == self.spec
            && canvas.node(&edit.key).is_some_and(|n| edit.matches(n))
            && self.account.as_ref().is_none_or(|scope| scope.current(canvas, cx))
    }

    fn rows(&self, cx: &App) -> Vec<&Entry> {
        let query = self.query.read(cx).value().trim().to_lowercase();
        self.roles.iter().chain(&self.builtin).filter(|row| row.matches_query(&query)).collect()
    }
}

impl Canvas {
    pub(in crate::canvas) fn builtin_voices(voices: &[Value], query: &str) -> Vec<(String, String, String)> {
        let query = query.trim().to_lowercase();
        voices
            .iter()
            .filter_map(Entry::builtin)
            .filter(|entry| entry.matches_query(&query))
            .map(|entry| (entry.voice, entry.label, entry.note))
            .collect()
    }

    pub(in crate::canvas) fn voice_row(row: Stateful<Div>, name: String, note: String, selected: bool, p: Palette) -> Stateful<Div> {
        row.child(div().min_w_0().max_w(px(164.)).truncate().t_small().child(name))
            .child(div().flex_1().min_w_0().t_caption().truncate().text_color(p.tertiary).child(note))
            .when(selected, |row| row.child(icon("check", 16, p.accent)))
    }

    pub(in crate::canvas::inspector) fn open_voices(&mut self, target: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.inspector.active else { return };
        let draft = &edit.value["draft"];
        let Some(model) = self.audio_model(draft) else {
            return;
        };
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvas.audio.searchVoices")));
        let account = (self.owner() && draft["audio"]["operation"] == "speech").then(|| Scope::new(self, cx));
        let picker = Voices {
            target,
            editor: edit.editor.entity_id(),
            account,
            model: draft["model"].clone(),
            spec: draft["audio"].clone(),
            query: query.clone(),
            scroll: ScrollHandle::new(),
            active: 0,
            roles: vec![],
            builtin: array(&model["voices"]).iter().filter_map(Entry::builtin).collect(),
            request: None,
            checking: false,
            failed: false,
            sample: None,
        };
        if !picker.matches(self, cx) {
            return;
        }
        self.inspector.voices = Some(picker);
        cx.subscribe_in(&query, window, |this, query, event: &InputEvent, window, cx| {
            let Some(picker) = this.inspector.voices.as_mut().filter(|p| p.query == *query) else { return };
            match event {
                InputEvent::Change => {
                    picker.active = 0;
                    picker.scroll.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if !query.read(cx).is_composing() => {
                    let choice = picker.rows(cx).get(picker.active).copied().cloned();
                    if let Some(entry) = choice {
                        this.select_voice(entry, window, cx);
                    }
                }
                _ => {}
            }
        })
        .detach();
        self.voice_roles(None, window, cx);
        cx.notify();
    }

    fn select_voice(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if !self.inspector.voices.as_ref().is_some_and(|p| !p.checking && p.matches(self, cx)) {
            return;
        }
        if entry.role.is_some() {
            return self.voice_roles(Some(entry), window, cx);
        }
        self.apply_voice(entry, window, cx);
    }

    fn apply_voice(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.voices = None;
        self.focus.focus(window, cx);
        let Some(edit) = &self.inspector.active else { return };
        let mut value = edit.value.clone();
        let draft = &mut value["draft"];
        if let Some(role) = entry.role {
            draft["model"] = role.model;
            draft["audio"] = role.spec;
        } else {
            draft["audio"]["voice"] = json!(entry.voice);
        }
        self.normalize_draft(&mut value, cx);
        self.set_parameters(value, false, true, window, cx);
        cx.notify();
    }

    // 套用前按最新的团队身份、角色参数与模型目录复核，保存仍走编辑器原有的版本校验
    fn voice_roles(&mut self, wanted: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.inspector.voices else { return };
        let Some(scope) = picker.account.clone() else { return };
        let ticket = picker.query.entity_id();
        let verify = wanted.is_some();
        picker.checking = verify;
        picker.failed = false;
        picker.request = Some(cx.spawn_in(window, async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                scope.profile().await?;
                let roles = scope.client.get::<Option<Vec<Value>>>("/api/characters").await?.unwrap_or_default();
                let review = if verify {
                    let models = scope.client.get::<Vec<Value>>("/api/audio-models").await?;
                    Some((models, scope.snapshot().await))
                } else {
                    None
                };
                Ok::<_, Error>((roles, review))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.inspector.voices.as_ref().is_some_and(|p| p.query.entity_id() == ticket && p.matches(this, cx)) {
                    return;
                }
                let Some(picker) = &mut this.inspector.voices else { return };
                picker.request = None;
                picker.checking = false;
                cx.notify();
                let (roles, review) = match result {
                    Ok(reply) => reply,
                    Err(Error::Unauthorized) => {
                        this.inspector.voices = None;
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        return;
                    }
                    Err(Error::WorkspaceGone) => return this.deny_access(cx),
                    Err(_) => {
                        picker.roles.clear();
                        picker.failed = true;
                        return;
                    }
                };
                if let Some((models, snapshot)) = review {
                    let snapshot = this.check_media_access(snapshot, cx);
                    if matches!(snapshot, Err(Error::Unauthorized)) {
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    let current = snapshot.is_ok_and(|snapshot| {
                        this.inspector.active.as_ref().is_some_and(|edit| {
                            snapshot.content.nodes.iter().any(|node| {
                                if !edit.matches(node) {
                                    return false;
                                }
                                let base = fields(node);
                                base["draft"] == edit.base["draft"] && base["inputs"] == edit.base["inputs"]
                            })
                        })
                    });
                    if !current {
                        this.inspector.voices = None;
                        if !this.denied {
                            this.load(true, cx);
                            toast::error(cx, t("canvas.history.changed"));
                        }
                        return;
                    }
                    this.inspector.audio = Some(models);
                }
                let models = this.inspector.audio.as_deref().unwrap_or_default();
                let roles: Vec<_> = roles.iter().filter_map(|person| Entry::role(person, models)).collect();
                if let Some(entry) = wanted {
                    if roles.contains(&entry) {
                        this.apply_voice(entry, window, cx);
                    } else {
                        this.dismiss_voices(window, cx);
                        toast::error(cx, t("canvas.history.changed"));
                    }
                    return;
                }
                let paths = roles.iter().filter_map(|r| r.role.as_ref()?.cover.clone()).collect();
                if let Some(picker) = &mut this.inspector.voices {
                    picker.roles = roles;
                    this.store.update(cx, |store, cx| store.ensure_images(paths, cx));
                }
            });
        }));
        cx.notify();
    }

    fn dismiss_voices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.voices = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn move_voice(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.inspector.voices else { return };
        if picker.query.read(cx).is_composing() {
            return;
        }
        cx.stop_propagation();
        let count = picker.rows(cx).len();
        picker.active = picker.active.saturating_add_signed(delta).min(count.saturating_sub(1));
        picker.scroll.scroll_to_item(picker.active);
        cx.notify();
    }

    pub(in crate::canvas::inspector) fn reconcile_voices(&mut self, cx: &App) {
        if self.inspector.voices.as_ref().is_some_and(|picker| !picker.matches(self, cx)) {
            self.inspector.voices = None;
        }
    }

    pub(in crate::canvas::inspector) fn voice_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.inspector.voices.as_ref()?;
        if !picker.matches(self, cx) {
            return None;
        }
        let p = cx.theme();
        let rows = picker.rows(cx);
        let mut list = div().id("canvas-voice-list").min_h_0().flex_1().v_flex().overflow_y_scroll().track_scroll(&picker.scroll);
        if rows.is_empty() && picker.request.is_none() {
            list =
                list.child(div().px(px(12.)).py(px(16.)).text_center().t_small().text_color(p.secondary).child(t("canvas.audio.noVoices")));
        }
        let people = rows.iter().take_while(|r| r.role.is_some()).count();
        for (index, entry) in rows.into_iter().enumerate() {
            let selected = entry.selected(picker);
            let name = entry.label.clone();
            let note = entry.note.clone();
            let id = entry.role.as_ref().map_or_else(|| format!("voice-{}", entry.voice), |role| format!("voice-role-{}", role.id));
            let mut row = menu::row(SharedString::from(id), p, picker.active == index)
                .role(Role::Button)
                .aria_label(format!("{name} {note}"))
                .aria_selected(selected);
            if let Some(role) = &entry.role {
                let image = role.cover.as_ref().and_then(|file| self.store.read(cx).image(file));
                let cover = div()
                    .size(px(24.))
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden();
                row = row.child(if let Some(image) = image {
                    cover.child(img(image).size_full().object_fit(ObjectFit::Cover))
                } else {
                    cover.child(icon("asset-character", 16, p.tertiary))
                });
            }
            let choice = entry.clone();
            let listen = self.sample_button(picker, entry, index, p, cx);
            let row = Self::voice_row(row, name, note, selected, p).child(listen).when(!picker.checking, |row| {
                row.on_click(cx.listener(move |this, _, window, cx| this.select_voice(choice.clone(), window, cx)))
            });
            list = list.child(
                div()
                    .v_flex()
                    .flex_none()
                    .when(index == 0 && people > 0, |d| {
                        d.child(div().px(px(8.)).py(px(4.)).t_caption().text_color(p.tertiary).child(t("canvasLibrary.title")))
                    })
                    .when(index == people && people > 0, |d| d.child(menu::separator(p)))
                    .child(row),
            );
        }
        // 用未筛选的条目数定位弹层，搜到少量结果时输入框停在原位
        let count = (picker.roles.len() + picker.builtin.len()).max(2);
        let heading = if picker.account.is_some() { 36. } else { 0. };
        let mut body = menu::card(p)
            .id("canvas-voice-picker")
            .w(px(330.))
            .h(px((58. + heading + count as f32 * 36.).min(380.)))
            .max_h(window.viewport_size().height - px(34.))
            .gap(px(6.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_voice(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_voice(1, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.dismiss_voices(window, cx);
                cx.stop_propagation();
            }))
            .child(field::input(&picker.query, window, cx));
        if picker.request.is_some() {
            body = body.child(label(t("canvas.addTo.loading"), p));
        } else if picker.failed {
            body = body.child(
                div().h_flex().items_center().px(px(6.)).gap(px(8.)).child(label(t("canvasLibrary.loadFailed"), p)).child(
                    button::outline("voice-retry", t("common.retry"))
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| this.voice_roles(None, window, cx))),
                ),
            );
        }
        let target = cx.weak_entity();
        let popup =
            popup::popup(window, cx, picker.target, Place::new(Side::Below, Align::End, 5.), body.child(list), move |window, cx| {
                let _ = target.update(cx, |this, cx| this.dismiss_voices(window, cx));
            });
        let _ = window.use_keyed_state("voice-search-focus", cx, |window, cx| picker.query.update(cx, |input, cx| input.focus(window, cx)));
        Some(popup)
    }
}
