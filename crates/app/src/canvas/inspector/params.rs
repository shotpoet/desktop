//! 根据参考输入选择模型开放的规格，按生成方式取单价上限

use serde_json::{Value, json};
use shotpoet_core::api::models::{Capabilities, InputCounts, InputMode, Kind, Model, pricing_key};

use super::{array, string};

pub(super) fn kind(draft: &Value) -> Kind {
    match string(&draft["kind"]) {
        "image" => Kind::Image,
        "video" => Kind::Video,
        _ => Kind::Other,
    }
}

pub(super) fn counts(inputs: &Value) -> InputCounts {
    let mut counts = InputCounts::default();
    for input in array(inputs) {
        match string(&input["role"]) {
            "start" | "ref" => counts.references += 1,
            "end" => counts.end_frame = true,
            "video" => counts.videos += 1,
            "audio" => counts.audios += 1,
            _ => {}
        }
    }
    counts
}

pub(in crate::canvas) fn mode(draft: &Value, inputs: &Value) -> InputMode {
    let mode = InputMode::of(kind(draft), counts(inputs));
    if mode == InputMode::Image && draft["subjects"] == true && kind(draft) == Kind::Video { InputMode::Reference } else { mode }
}

pub(super) fn model<'a>(draft: &Value, models: &'a [Model]) -> Option<&'a Model> {
    let mut matching = models.iter().filter(|m| m.kind == kind(draft));
    matching.clone().find(|m| m.id == draft["model"]).or_else(|| matching.clone().find(|m| m.is_default)).or_else(|| matching.next())
}

/// 新草稿的内容：`last` 为该类型上次选用的模型与参数，型号已下架时改用默认型号。参数按各生成方式的合集修正，放入输入后再按生成方式修正
pub(super) fn defaults(media: &str, last: &Value, models: &[Model]) -> Value {
    let mut result = json!({"kind":media,"model":"","prompt":[],"ratio":"16:9","resolution":"","quality":"","outputs":1});
    if media == "audio" {
        result["audio"] = json!({"operation":"speech"});
    } else {
        if let (Some(fields), Some(last)) = (result.as_object_mut(), last.as_object()) {
            fields.extend(last.clone());
        }
        if let Some(model) = model(&result, models) {
            fit(&mut result, model, model.capabilities_of(None));
        }
    }
    result
}

pub(in crate::canvas) fn normalize(draft: &mut Value, inputs: &Value, models: &[Model]) {
    if draft["audio"].is_object() || draft["videoEdit"].is_object() {
        return;
    }
    let Some(model) = model(draft, models) else { return };
    let mode = mode(draft, inputs);
    fit(draft, model, model.capabilities_of(Some(mode)));
}

fn fit(draft: &mut Value, model: &Model, specs: &Capabilities) {
    draft["model"] = json!(model.id);
    // 型号不能以当前的生成方式使用，换掉输入或型号前保留原来的参数
    if specs.resolutions.is_empty() {
        return;
    }
    let pick = |options: &[String], current: &Value, preferred: &[&str]| {
        options
            .iter()
            .find(|s| *s == current)
            .or_else(|| preferred.iter().find_map(|value| options.iter().find(|s| s == value)))
            .or_else(|| options.first())
            .cloned()
            .unwrap_or_default()
    };
    let resolution = pick(&specs.resolutions, &draft["resolution"], &[]);
    let ratios = specs.ratios_by_resolution.get(&resolution).unwrap_or(&specs.ratios);
    let qualities = model.qualities_of(&resolution, specs);
    draft["ratio"] = json!(pick(ratios, &draft["ratio"], &["16:9", "1:1"]));
    draft["quality"] = json!(pick(&qualities, &draft["quality"], &["medium"]));
    draft["resolution"] = json!(resolution);
    draft["outputs"] = json!(draft["outputs"].as_i64().unwrap_or(1).clamp(1, 4));
    if model.kind == Kind::Video {
        let durations = specs.duration_by_resolution.get(&resolution).unwrap_or(&specs.durations);
        let duration = draft["duration"].as_i64().unwrap_or(5);
        draft["duration"] = json!(durations.iter().min_by_key(|&&x| x.abs_diff(duration)).copied().unwrap_or(duration));
        draft["sound"] = json!(specs.sound == "on" || (specs.sound == "optional" && draft["sound"] != false));
    } else if !specs.transparent && draft.get("transparent").is_some() {
        draft["transparent"] = json!(false);
    }
}

pub(in crate::canvas) fn unit_price(model: &Model, draft: &Value, inputs: &Value) -> Option<i64> {
    let key = pricing_key(string(&draft["resolution"]), string(&draft["quality"]));
    let mode = mode(draft, inputs);
    let seconds = draft["duration"].as_i64().unwrap_or_default();
    let price = model.timed_unit_price(&key, mode, seconds)?;
    let extra = if mode == InputMode::Reference {
        let step = model.reference_pricing.get(&key).copied().or(model.reference_credits).unwrap_or(0);
        step * i64::from(counts(inputs).references.saturating_sub(2))
    } else {
        0
    };
    Some(price + extra)
}

// 音频和视频编辑草稿按服务端保存的字段与默认值核对
pub(super) fn fixed_fields(draft: &mut Value) {
    let video = draft["videoEdit"].is_object();
    if !video && !draft["audio"].is_object() {
        return;
    }
    if let Some(fields) = draft.as_object_mut() {
        fields.remove("subjects");
    }
    draft["ratio"] = json!("");
    draft["resolution"] = json!("");
    draft["quality"] = json!("");
    if video || draft["duration"].is_null() {
        draft["duration"] = json!(0);
    }
    draft["sound"] = json!(false);
    draft["transparent"] = json!(false);
    draft["outputs"] = json!(1);
    let spec = if video { "videoEdit" } else { "audio" };
    if let Some(fields) = draft[spec].as_object_mut() {
        fields
            .retain(|_, v| !(v.is_null() || *v == false || *v == "" || v.as_f64() == Some(0.) || v.as_array().is_some_and(Vec::is_empty)));
    }
}

pub(super) fn from_record(record: &Value) -> Value {
    let mut draft = json!({"outputs":array(&record["outputs"]).len().max(1)});
    for field in ["kind", "model", "prompt", "ratio", "resolution", "quality", "duration", "sound", "transparent", "videoEdit", "audio"] {
        if !record[field].is_null() {
            draft[field] = record[field].clone()
        }
    }
    if record["singleSubject"] == true {
        draft["subjects"] = json!(true);
    }
    if let Some(spec) = draft["videoEdit"].as_object_mut() {
        for field in ["authorized", "length", "seconds", "detached", "width", "height"] {
            spec.remove(field);
        }
        if let Some(items) = spec.get_mut("segments").and_then(Value::as_array_mut) {
            for item in items {
                if let Some(segment) = item.as_object_mut() {
                    segment.retain(|key, _| matches!(key.as_str(), "start" | "end"));
                }
            }
        }
        let prompt: String = array(&record["prompt"]).iter().filter_map(Value::as_str).collect();
        draft["prompt"] = json!([prompt]);
    }
    if let Some(spec) = draft["audio"].as_object_mut() {
        spec.remove("characters");
        spec.remove("seconds");
    }
    fixed_fields(&mut draft);
    draft
}
