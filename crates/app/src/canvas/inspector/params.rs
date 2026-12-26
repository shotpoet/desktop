//! 根据参考输入选择模型开放的规格，按生成方式取单价上限

use serde_json::{Value, json};
use shotpoet_core::api::models::{InputCounts, InputMode, Kind, Model, pricing_key};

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

pub(super) fn mode(draft: &Value, inputs: &Value) -> InputMode {
    let mode = InputMode::of(kind(draft), counts(inputs));
    if mode == InputMode::Image && draft["subjects"] == true && kind(draft) == Kind::Video { InputMode::Reference } else { mode }
}

pub(super) fn model<'a>(draft: &Value, models: &'a [Model]) -> Option<&'a Model> {
    let mut matching = models.iter().filter(|m| m.kind == kind(draft));
    matching.clone().find(|m| m.id == draft["model"]).or_else(|| matching.clone().find(|m| m.is_default)).or_else(|| matching.next())
}

pub(super) fn defaults(media: &str, models: &[Model]) -> Value {
    let mut result = json!({"kind":media,"model":"","prompt":[],"ratio":"16:9","resolution":"","quality":"","outputs":1});
    if media == "audio" {
        result["audio"] = json!({"operation":"speech"});
    } else {
        normalize(&mut result, &Value::Null, models);
    }
    result
}

pub(in crate::canvas) fn normalize(draft: &mut Value, inputs: &Value, models: &[Model]) {
    if draft["audio"].is_object() || draft["videoEdit"].is_object() {
        return;
    }
    let Some(model) = model(draft, models) else { return };
    draft["model"] = json!(model.id);
    let specs = model.capabilities_of(Some(mode(draft, inputs)));
    let pick = |options: &[String], current: &Value, preferred: &str| {
        options
            .iter()
            .find(|s| *s == current)
            .or_else(|| options.iter().find(|s| *s == preferred))
            .or_else(|| options.first())
            .cloned()
            .unwrap_or_default()
    };
    let resolution = pick(&specs.resolutions, &draft["resolution"], "");
    let ratios = specs.ratios_by_resolution.get(&resolution).unwrap_or(&specs.ratios);
    let qualities = model.qualities_of(&resolution, specs);
    draft["ratio"] = json!(pick(ratios, &draft["ratio"], "16:9"));
    draft["quality"] = json!(pick(&qualities, &draft["quality"], "medium"));
    draft["resolution"] = json!(resolution);
    draft["outputs"] = json!(draft["outputs"].as_i64().unwrap_or(1).clamp(1, 4));
    if model.kind == Kind::Video {
        let durations = specs.duration_by_resolution.get(&resolution).unwrap_or(&specs.durations);
        let duration = draft["duration"].as_i64().unwrap_or(5);
        draft["duration"] = json!(durations.iter().min_by_key(|&&x| x.abs_diff(duration)).copied().unwrap_or(duration));
        draft["sound"] = json!(specs.sound == "on" || (specs.sound == "optional" && draft["sound"] != false));
    } else if !specs.transparent {
        draft.as_object_mut().unwrap().remove("transparent");
    }
}

pub(super) fn unit_price(model: &Model, draft: &Value, inputs: &Value) -> Option<i64> {
    let key = pricing_key(string(&draft["resolution"]), string(&draft["quality"]));
    let mode = mode(draft, inputs);
    let seconds = draft["duration"].as_i64().unwrap_or_default();
    let timed = model
        .duration_pricing
        .get(mode.pricing_name().unwrap_or("text"))
        .and_then(|by| by.get(&key))
        .and_then(|rates| rates.get(&seconds.to_string()))
        .copied();
    let price = timed.or_else(|| model.unit_price(&key, mode))?;
    let extra = if mode == InputMode::Reference {
        let step = model.reference_pricing.get(&key).copied().or(model.reference_credits).unwrap_or(0);
        step * i64::from(counts(inputs).references.saturating_sub(2))
    } else {
        0
    };
    Some(price + extra)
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
        for field in ["authorized", "length", "seconds"] {
            spec.remove(field);
        }
        draft["outputs"] = json!(1);
    }
    if let Some(spec) = draft["audio"].as_object_mut() {
        spec.remove("characters");
        spec.remove("seconds");
    }
    draft
}

/// 图片和视频在已生成的节点中修改参数时，以当前版本为前提发起
pub(super) fn version_payload(node: &Value, draft: &Value, price: Option<i64>, client_key: &str) -> Value {
    let record = &node["generation"];
    let mut body = draft.clone();
    body["canvas"] = json!({"node":node["key"],"version":record["key"]});
    body["requestId"] = json!(format!(
        "{}-{}",
        client_key,
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
    ));
    for field in ["refs", "audios", "videos"] {
        body[field] = Value::Array(array(&record[field]).iter().filter_map(Value::as_str).map(|url| json!({"url":url})).collect());
    }
    if let Some(url) = record["endFrame"].as_str().filter(|s| !s.is_empty()) {
        body["endFrame"] = json!({"url":url});
    }
    for field in ["source", "sources"] {
        if !record[field].is_null() {
            body[field] = record[field].clone();
        }
    }
    if let Some(price) = price {
        body["maxUnitCredits"] = json!(price);
    }
    body
}
