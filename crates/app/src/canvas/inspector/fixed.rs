//! 音频和视频编辑的型号与计价独立于图片和视频生成目录

mod picker;
mod quote;
mod ranges;
mod segments;

pub(super) use ranges::Ranges;

use super::controls::{label, seconds, section, toggle};
use super::*;

fn offers(models: &[Value], draft: &Value) -> Vec<(String, Value)> {
    let operation = draft["audio"].get("operation").unwrap_or(&draft["videoEdit"]["operation"]);
    models.iter().filter(|m| m["operation"] == *operation).map(|m| (string(&m["name"]).to_owned(), m["id"].clone())).collect()
}

fn choose<'a>(items: &'a [Value], key: &str, value: &Value) -> Option<&'a Value> {
    items.iter().find(|item| item[key] == *value).or_else(|| items.first())
}

fn bounded(value: &Value, default: i64, min: &Value, max: &Value) -> Value {
    let lower = min.as_i64().unwrap_or(1);
    json!(value.as_i64().unwrap_or(default).clamp(lower, max.as_i64().unwrap_or(default).max(lower)))
}

pub(super) fn remove(spec: &mut Value, key: &str) {
    if let Some(object) = spec.as_object_mut() {
        object.remove(key);
    }
}

impl Canvas {
    pub(super) fn remember_video_model(&mut self, draft: &Value) {
        let operation = string(&draft["videoEdit"]["operation"]);
        self.inspector.ranges.preferred.insert(operation.to_owned(), string(&draft["model"]).to_owned());
    }

    pub(super) fn fit_video_model(&self, value: &mut Value) {
        let Some(model) = self.video_edit_model(&value["draft"]) else { return };
        let duration = self.video_length(value).unwrap_or(f64::INFINITY);
        let spec = &mut value["draft"]["videoEdit"];
        if let Some(parts) = segments::read(spec).filter(|v| !v.is_empty()) {
            spec["segments"] = json!(segments::Limits::of(model).adjusted(&parts, duration));
        }
        if let Some(at) = spec["at"].as_f64().filter(|t| *t > 0.)
            && duration.is_finite()
        {
            if let Some(range) = segments::Limits::of(model).extend(spec["direction"] == "before", duration) {
                spec["at"] = json!(at.clamp(range.start, range.end));
            } else {
                remove(spec, "at");
            }
        }
    }

    pub(in crate::canvas) fn operation_available(&self, op: &str, video: bool) -> bool {
        let models = if video { &self.inspector.video } else { &self.inspector.audio };
        models.as_ref().is_some_and(|items| items.iter().any(|m| m["operation"] == op))
    }

    pub(in crate::canvas) fn fetch_fixed_models(&mut self, cx: &mut Context<Self>) {
        if self.inspector.fetching || self.inspector.audio.is_some() {
            return;
        }
        let client = self.client(cx);
        self.inspector.fetching = true;
        cx.spawn(async move |this, cx| {
            let (audio, video) = shotpoet_core::spawn(async move {
                let (audio, video) =
                    tokio::join!(client.get::<Vec<Value>>("/api/audio-models"), client.get::<Vec<Value>>("/api/video-edit-models"),);
                (audio.unwrap_or_default(), video.unwrap_or_default())
            })
            .await
            .unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.inspector.fetching = false;
                this.inspector.audio = Some(audio);
                this.inspector.video = Some(video);
                if let Some(edit) =
                    this.inspector.active.as_ref().filter(|edit| edit.kind == "draft" && string(&edit.value["draft"]["model"]).is_empty())
                {
                    let mut value = edit.value.clone();
                    this.normalize_draft(&mut value, cx);
                    this.inspector.active.as_mut().unwrap().value = value;
                    this.schedule_save(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::canvas) fn normalize_draft(&self, value: &mut Value, cx: &App) {
        let inputs = value["inputs"].clone();
        let draft = &mut value["draft"];
        if draft["audio"].is_object() {
            let models = self.inspector.audio.as_deref().unwrap_or_default();
            let operation = string(&draft["audio"]["operation"]).to_owned();
            let Some(model) = models
                .iter()
                .find(|m| m["id"] == draft["model"] && m["operation"] == operation)
                .or_else(|| models.iter().find(|m| m["operation"] == operation))
                .or_else(|| models.first())
            else {
                return;
            };
            draft["model"] = model["id"].clone();
            draft["audio"]["operation"] = model["operation"].clone();
            if let Some(voice) = choose(array(&model["voices"]), "id", &draft["audio"]["voice"]) {
                draft["audio"]["voice"] = voice["id"].clone();
            }
            if matches!(string(&model["operation"]), "effect" | "music") && model["maxSeconds"].is_number() {
                draft["duration"] = bounded(
                    &draft["duration"],
                    if model["operation"] == "music" { 30 } else { 5 },
                    &model["minSeconds"],
                    &model["maxSeconds"],
                );
            }
        } else if draft["videoEdit"].is_object() {
            let models = self.inspector.video.as_deref().unwrap_or_default();
            let operation = string(&draft["videoEdit"]["operation"]);
            let preferred = self.inspector.ranges.preferred.get(operation);
            let mut choices = models.iter().filter(|m| m["operation"] == operation);
            let Some(model) = choices
                .clone()
                .find(|m| m["id"] == draft["model"])
                .or_else(|| choices.clone().find(|m| preferred.is_some_and(|id| m["id"] == *id)))
                .or_else(|| choices.next())
            else {
                return;
            };
            params::video_edit_fields(draft);
            draft["model"] = model["id"].clone();
            let spec = &mut draft["videoEdit"];
            if let Some(tier) = choose(array(&model["tiers"]), "key", &spec["tier"]) {
                spec["tier"] = tier["key"].clone();
            }
            if !segments::editable(string(&model["operation"])) || array(&spec["segments"]).is_empty() {
                remove(spec, "segments");
            }
            if model["operation"] == "extend" {
                if !array(&model["directions"]).contains(&spec["direction"]) {
                    if let Some(first) = array(&model["directions"]).first() {
                        spec["direction"] = first.clone();
                    } else {
                        remove(spec, "direction");
                    }
                    remove(spec, "at");
                }
                let max = model["maxAdded"].as_i64().unwrap_or(1);
                spec["added"] = bounded(&spec["added"], 5, &model["minAdded"], &json!(max));
            } else {
                for key in ["direction", "added", "at"] {
                    remove(spec, key);
                }
            }
            if model["keepAudio"] == true || !array(&spec["segments"]).is_empty() {
                if spec["keepAudio"].is_null() {
                    spec["keepAudio"] = json!(true);
                }
            } else {
                remove(spec, "keepAudio");
            }
            if !matches!(string(&model["operation"]), "motion" | "swap") || spec["authorized"] != true {
                remove(spec, "authorized");
            }
        } else {
            params::normalize(draft, &inputs, &self.store.read(cx).acct.models);
        }
    }

    pub(super) fn unit_price(&self, edit: &Edit, cx: &App) -> Option<i64> {
        self.price_of(&edit.value, cx)
    }

    pub(super) fn price_of(&self, value: &Value, cx: &App) -> Option<i64> {
        let draft = &value["draft"];
        if draft["audio"].is_object() {
            let model = self.inspector.audio.as_ref()?.iter().find(|m| m["id"] == draft["model"])?;
            return model["credits"].as_i64();
        }
        if draft["videoEdit"].is_object() {
            let model = self.video_edit_model(draft)?;
            let tier = quote::tier(model, &draft["videoEdit"])?;
            return tier["credits"].as_i64()?.checked_add(tier["sourceCredits"].as_i64().unwrap_or(0));
        }
        let model = self.store.read(cx).model(string(&draft["model"]))?;
        params::unit_price(model, draft, &value["inputs"])
    }

    pub(super) fn credit_label(&self, edit: &Edit, cx: &App) -> Option<String> {
        self.quote_label(&edit.value, cx)
    }

    pub(super) fn quote_label(&self, value: &Value, cx: &App) -> Option<String> {
        let unit = self.price_of(value, cx)?;
        if let Some(total) = self.estimated_credits(value, cx) {
            return Some(format!("{} {}", crate::ui::number::integer(total), t("common.credits")));
        }
        let draft = &value["draft"];
        if draft["audio"].is_object() {
            let model = self.inspector.audio.as_ref()?.iter().find(|m| m["id"] == draft["model"])?;
            return Some(t_with(&format!("canvas.audio.price.{}", string(&model["unit"])), &[("credits", unit.to_string())]));
        }
        if draft["videoEdit"].is_object() {
            return Some(t_with("canvas.videoEdit.price", &[("credits", unit.to_string())]));
        }
        Some(t_with("composer.perSecond", &[("price", unit.to_string())]))
    }

    pub(in crate::canvas) fn estimated_credits(&self, value: &Value, cx: &App) -> Option<i64> {
        let unit = self.price_of(value, cx)?;
        let draft = &value["draft"];
        let inputs = &value["inputs"];
        let media_seconds =
            || array(inputs).iter().find(|i| matches!(string(&i["role"]), "audio" | "video")).and_then(|input| self.source_seconds(input));
        let whole = |n: f64| ((n - 1e-6).ceil() as i64).max(1);
        if draft["audio"].is_object() {
            let model = self.inspector.audio.as_ref()?.iter().find(|m| m["id"] == draft["model"])?;
            let quantity = match string(&model["unit"]) {
                "call" => 1.,
                "minute" => {
                    let secs = if matches!(string(&model["operation"]), "separate" | "dub") {
                        media_seconds()?
                    } else {
                        draft["duration"].as_f64()?
                    };
                    secs / 60.
                }
                _ => {
                    let text = self.prompt_text(value);
                    let style = string(&draft["audio"]["style"]).trim();
                    let extra = if model["countsStyle"] == true && !style.is_empty() { style.chars().count() + 2 } else { 0 };
                    (text.trim().chars().count() + extra) as f64 / 1000.
                }
            };
            return Some(whole(unit as f64 * quantity));
        }
        let spec = &draft["videoEdit"];
        if spec.is_object() {
            return quote::video_cost(self.video_edit_model(draft)?, spec, self.video_length(value));
        }
        let model = self.store.read(cx).model(string(&draft["model"]))?;
        let mut duration = 1;
        if draft["kind"] == "video" {
            duration = draft["duration"].as_i64()?.max(1);
            if model.capabilities_of(Some(params::mode(draft, inputs))).video_seconds {
                let seconds = array(inputs)
                    .iter()
                    .filter(|i| i["role"] == "video")
                    .try_fold(0., |sum, input| Some(sum + self.source_seconds(input)?))?;
                if seconds > 0. {
                    duration = duration.checked_add(whole(seconds))?;
                }
            }
        }
        unit.checked_mul(duration)?.checked_mul(draft["outputs"].as_i64().unwrap_or(1).max(1))
    }

    pub(super) fn operation_control(&self, edit: &Edit, cx: &Context<Self>) -> Option<AnyElement> {
        let draft = &edit.value["draft"];
        let audio = draft["kind"] == "audio";
        let models = if audio { self.inspector.audio.as_ref() } else { self.inspector.video.as_ref() }?;
        if models.is_empty() {
            return None;
        }
        let ops: &[&str] = if audio { &["speech", "effect", "music", "dub", "separate"] } else { &["edit", "extend", "swap", "motion"] };
        let group = if audio { "audioTools" } else { "videoEditTools" };
        let mut choices = Vec::new();
        if !audio {
            choices.push((t("common.video"), json!("normal")));
        }
        for &op in ops {
            if !models.iter().any(|m| m["operation"] == op) {
                continue;
            }
            choices.push((t(&format!("canvasInspector.{group}.{op}")), json!(op)));
        }
        let value = draft[if audio { "audio" } else { "videoEdit" }].get("operation").cloned().unwrap_or(json!("normal"));
        if edit.kind == "generation" {
            choices.retain(|(_, v)| *v == value);
        }
        Some(self.pick("operation", t("canvasInspector.audioUse"), &value, choices, cx))
    }

    pub(super) fn fixed_controls(&self, edit: &Edit, cx: &Context<Self>) -> Div {
        let draft = &edit.value["draft"];
        let audio = draft["kind"] == "audio";
        let models = if audio { self.inspector.audio.as_deref() } else { self.inspector.video.as_deref() }.unwrap_or_default();
        let mut block = section().child(self.pick("model", t("common.model"), &draft["model"], offers(models, draft), cx));
        let Some(model) = models.iter().find(|m| m["id"] == draft["model"] && (audio || m["operation"] == draft["videoEdit"]["operation"]))
        else {
            return block;
        };
        if audio {
            let spec = &draft["audio"];
            if !array(&model["voices"]).is_empty() {
                let voices = array(&model["voices"]).iter().map(|v| (string(&v["name"]).to_owned(), v["id"].clone())).collect();
                block = block.child(self.pick("audio.voice", t("canvas.audio.voice"), &spec["voice"], voices, cx));
            }
            if let (Some(min), Some(max)) = (model["speed"]["min"].as_f64(), model["speed"]["max"].as_f64()) {
                let speeds = ((min * 10.).ceil() as i32..=((max * 10.).floor() as i32).min(100))
                    .map(|n| (format!("{:.1}×", n as f64 / 10.), json!(n as f64 / 10.)))
                    .collect();
                block = block.child(self.pick(
                    "audio.speed",
                    t("canvas.audio.speed"),
                    &json!(spec["speed"].as_f64().unwrap_or(1.)),
                    speeds,
                    cx,
                ));
            }
            for key in ["instrumental", "loop"] {
                if model[key] == true {
                    block = block.child(self.pick(
                        &format!("audio.{key}"),
                        t(&format!("canvas.audio.{key}")),
                        &json!(spec[key] == true),
                        toggle(),
                        cx,
                    ));
                }
            }
            if model["style"] == true || (model["maxLyrics"].as_i64().is_some_and(|n| n > 0) && spec["instrumental"] != true) {
                let key = audio_key(&edit.value);
                block =
                    block.child(label(t(&format!("canvas.audio.{key}")), cx.theme())).child(Textarea::new(&edit.audio_input).h(px(78.)));
            }
            if matches!(string(&spec["operation"]), "music" | "effect")
                && let Some(upper) = model["maxSeconds"].as_i64()
            {
                block = block.child(self.pick(
                    "duration",
                    t("common.duration"),
                    &draft["duration"],
                    seconds(model["minSeconds"].as_i64().unwrap_or(1)..=upper.min(600)),
                    cx,
                ));
            }
        } else {
            let spec = &draft["videoEdit"];
            let tiers = array(&model["tiers"]);
            if tiers.len() > 1 {
                let choices = tiers
                    .iter()
                    .map(|tier| {
                        let key = string(&tier["key"]);
                        (
                            match key {
                                "standard" | "pro" => t(&format!("canvas.videoEdit.tiers.{key}")),
                                _ => key.to_owned(),
                            },
                            tier["key"].clone(),
                        )
                    })
                    .collect();
                block = block.child(self.pick("videoEdit.tier", t("common.quality"), &spec["tier"], choices, cx));
            }
            if spec["operation"] == "extend" {
                let choices: Vec<_> = array(&model["directions"])
                    .iter()
                    .map(|d| (t(&format!("canvas.videoEdit.directions.{}", string(d))), d.clone()))
                    .collect();
                if choices.len() > 1 {
                    block = block.child(self.pick("videoEdit.direction", t("canvas.videoEdit.direction"), &spec["direction"], choices, cx));
                }
                let added = seconds(model["minAdded"].as_i64().unwrap_or(1)..=model["maxAdded"].as_i64().unwrap_or(1).min(180));
                block = block.child(self.pick("videoEdit.added", t("canvas.videoEdit.added"), &spec["added"], added, cx));
            }
            if segments::editable(string(&spec["operation"])) || spec["operation"] == "extend" {
                block = block.child(self.range_controls(edit, model, cx));
            }
            if model["keepAudio"] == true || !array(&spec["segments"]).is_empty() {
                block = block.child(self.pick(
                    "videoEdit.keepAudio",
                    t("canvas.videoEdit.keepAudio"),
                    &json!(spec["keepAudio"] != false),
                    toggle(),
                    cx,
                ));
            }
            if let Some(sum) = quote::sum(model, spec, self.video_length(&edit.value)) {
                block = block.child(label(sum, cx.theme()));
            }
            if matches!(string(&spec["operation"]), "swap" | "motion") {
                block = block.child(label(t("canvas.videoEdit.consent"), cx.theme())).child(self.pick(
                    "videoEdit.authorized",
                    t("common.confirm"),
                    &json!(spec["authorized"] == true),
                    toggle(),
                    cx,
                ));
            }
        }
        block
    }
}
