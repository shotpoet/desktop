//! 托管平台（Replicate、fal.ai、Pika）上各模型的输入字段名与取值不统一，按模型的输入 Schema 选字段并拼出视频请求的输入

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::{Error, RATIO_AUTO, Result, VideoRequest, http::go_sprint};

/// 下面是各项依次尝试的字段名，Schema 中有哪个用哪个
const START_IMAGE_FIELDS: &[&str] = &[
    "image_url",
    "start_image_url",
    "first_frame_url",
    "first_frame_image",
    "start_image",
    "image",
    "input_image",
    "first_frame",
    "init_image",
];
const DURATION_FIELDS: &[&str] = &["duration", "duration_s", "seconds", "duration_seconds"];
const RATIO_FIELDS: &[&str] = &["aspect_ratio", "ratio"];
const RESOLUTION_FIELDS: &[&str] = &["resolution"];
const SOUND_FIELDS: &[&str] = &["generate_audio", "audio", "with_audio", "enable_audio", "sound"];

/// JSON 的 `null` 按缺省值处理，与 Go 的 `json.Unmarshal` 一致
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// 模型输入的 JSON Schema：`properties` 为各字段，`definitions` 为字段经 `$ref` 引用的枚举等定义
#[derive(Clone, Debug, Default)]
pub(crate) struct ModelInputSchema {
    properties: BTreeMap<String, SchemaField>,
    definitions: BTreeMap<String, SchemaField>,
}

/// Schema 中的一个字段，枚举可能直接写在字段上，也可能经 `allOf`、`anyOf` 引用其他定义
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(from = "Option<RawField>")]
pub(crate) struct SchemaField {
    kind: Value,
    enumeration: Vec<Value>,
    reference: String,
    all_of: Vec<SchemaField>,
    any_of: Vec<SchemaField>,
}

#[derive(Deserialize)]
struct RawField {
    #[serde(default, rename = "type")]
    kind: Value,
    #[serde(default, rename = "enum", deserialize_with = "nullable")]
    enumeration: Vec<Value>,
    #[serde(default, rename = "$ref", deserialize_with = "nullable")]
    reference: String,
    #[serde(default, rename = "allOf", deserialize_with = "nullable")]
    all_of: Vec<SchemaField>,
    #[serde(default, rename = "anyOf", deserialize_with = "nullable")]
    any_of: Vec<SchemaField>,
}

impl From<Option<RawField>> for SchemaField {
    fn from(raw: Option<RawField>) -> Self {
        let Some(raw) = raw else { return Self::default() };

        Self { kind: raw.kind, enumeration: raw.enumeration, reference: raw.reference, all_of: raw.all_of, any_of: raw.any_of }
    }
}

impl ModelInputSchema {
    /// 由字段与定义组成的 Schema，没有字段时为空的 Schema
    pub(crate) fn new(properties: BTreeMap<String, SchemaField>, definitions: BTreeMap<String, SchemaField>) -> Self {
        if properties.is_empty() {
            return Self::default();
        }

        Self { properties, definitions }
    }

    /// 从 OpenAPI 文档的 `components.schemas` 中取出名为 `name` 的输入定义，其余定义供字段的 `$ref` 引用；没有字段时返回空的 Schema
    pub(crate) fn from_openapi(schemas: &BTreeMap<String, Value>, name: &str) -> Self {
        #[derive(Deserialize)]
        struct Input {
            #[serde(default, deserialize_with = "nullable")]
            properties: BTreeMap<String, SchemaField>,
        }

        let Some(raw) = schemas.get(name) else { return Self::default() };

        let Ok(input) = serde_json::from_value::<Input>(raw.clone()) else { return Self::default() };

        let definitions = schemas
            .iter()
            .filter_map(|(key, raw)| serde_json::from_value::<SchemaField>(raw.clone()).ok().map(|definition| (key.clone(), definition)))
            .collect();

        Self::new(input.properties, definitions)
    }

    /// 展开引用后字段的枚举项数，字段不存在时为空
    #[cfg(test)]
    pub(crate) fn enum_len(&self, name: &str) -> Option<usize> {
        self.properties.get(name).map(|field| self.resolve(field).enumeration.len())
    }

    /// 展开字段引用的定义，返回带枚举或类型的那一层
    fn resolve(&self, field: &SchemaField) -> SchemaField {
        let mut field = field.clone();

        for _ in 0..4 {
            if !field.enumeration.is_empty() || !field.kind.is_null() {
                return field;
            }

            if !field.reference.is_empty() {
                let name = field.reference.rsplit('/').next().unwrap_or_default();
                field = self.definitions.get(name).cloned().unwrap_or_default();
            } else if let Some(first) = field.all_of.first() {
                field = first.clone();
            } else if let Some(first) = field.any_of.first() {
                field = first.clone();
            } else {
                return field;
            }
        }

        field
    }

    /// 返回 Schema 中第一个存在的候选字段名；没有 Schema 时返回 `fallback`
    fn field(&self, candidates: &[&str], fallback: &str) -> Option<(String, SchemaField)> {
        if self.properties.is_empty() {
            return (!fallback.is_empty()).then(|| (fallback.to_owned(), SchemaField::default()));
        }

        candidates.iter().find_map(|candidate| self.properties.get(*candidate).map(|found| ((*candidate).to_owned(), self.resolve(found))))
    }
}

impl SchemaField {
    /// 字段的 `$ref`
    pub(crate) fn reference(&self) -> &str {
        &self.reference
    }

    /// 字段的类型，类型写成数组时取第一个不是 `null` 的
    fn type_name(&self) -> &str {
        match &self.kind {
            Value::String(name) => name,
            Value::Array(items) => items.iter().find_map(|item| item.as_str().filter(|text| *text != "null")).unwrap_or_default(),
            _ => "",
        }
    }

    /// 在字段的枚举中找与取值相符的一项（按 `matches` 比较），返回枚举原样的值；没有枚举时返回 `fallback`，有枚举但没有相符的项时为空
    fn pick(&self, matches: impl Fn(&str) -> bool, fallback: Value) -> Option<Value> {
        if self.enumeration.is_empty() {
            return Some(fallback);
        }

        self.enumeration.iter().find(|item| matches(&go_sprint(item))).map(go_number)
    }
}

/// 与 Go 把 JSON 数字读成 `float64` 再写出一致：整数值的浮点数写成整数
fn go_number(value: &Value) -> Value {
    match value {
        Value::Number(number) if number.is_f64() => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() < 1e15 => Value::from(float as i64),
            _ => value.clone(),
        },
        _ => value.clone(),
    }
}

/// 按 Schema 拼出视频请求的输入：提示词必填；有参考图时第一张作为首帧，按 `image` 转为上游接受的值；时长、比例、分辨率与声音在 Schema 中有对应字段时填写，
/// 枚举中没有对应项时比例与分辨率不填（由模型取默认值），时长报错；`fallback_image` 为拿不到 Schema 时首帧的字段名
pub(crate) async fn schema_input(
    schema: &ModelInputSchema,
    request: &VideoRequest,
    fallback_image: &str,
    image: impl AsyncFnOnce(&[u8]) -> Result<String>,
) -> Result<Map<String, Value>> {
    let mut input = Map::new();
    input.insert("prompt".to_owned(), Value::String(request.image.prompt.clone()));

    if let Some(first) = request.image.references.first() {
        let Some((name, _)) = schema.field(START_IMAGE_FIELDS, fallback_image) else {
            return Err(Error::msg("这个模型不接受首帧"));
        };

        input.insert(name, Value::String(image(first).await?));
    }

    if request.duration > 0
        && let Some((name, field)) = schema.field(DURATION_FIELDS, "duration")
    {
        let seconds = request.duration.to_string();
        let fallback = if field.type_name() == "string" { Value::String(seconds.clone()) } else { Value::from(request.duration) };

        let Some(value) = field.pick(|item| item.strip_suffix('s').unwrap_or(item) == seconds, fallback) else {
            return Err(Error::Message(format!("这个模型不支持 {} 秒的视频", request.duration)));
        };

        input.insert(name, value);
    }

    let ratio = &request.image.ratio;

    if !ratio.is_empty()
        && ratio != RATIO_AUTO
        && let Some((name, field)) = schema.field(RATIO_FIELDS, "aspect_ratio")
        && let Some(value) = field.pick(|item| item == ratio, Value::String(ratio.clone()))
    {
        input.insert(name, value);
    }

    let resolution = &request.image.resolution;

    if !resolution.is_empty()
        && let Some((name, field)) = schema.field(RESOLUTION_FIELDS, "")
        && let Some(value) = field.pick(|item| item.to_lowercase() == resolution.to_lowercase(), Value::String(resolution.to_lowercase()))
    {
        input.insert(name, value);
    }

    if let Some((name, field)) = schema.field(SOUND_FIELDS, "")
        && matches!(field.type_name(), "" | "boolean")
    {
        input.insert(name, Value::Bool(request.sound));
    }

    Ok(input)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn schemas(value: Value) -> BTreeMap<String, Value> {
        serde_json::from_value(value).unwrap()
    }

    fn request() -> VideoRequest {
        let mut request = VideoRequest { duration: 5, sound: true, ..Default::default() };
        request.image.prompt = "a cat".into();
        request.image.ratio = "16:9".into();
        request.image.resolution = "720P".into();
        request
    }

    async fn build(schema: &ModelInputSchema, request: &VideoRequest, fallback: &str) -> Result<Map<String, Value>> {
        schema_input(schema, request, fallback, async |data| Ok(format!("img:{}", data.len()))).await
    }

    #[tokio::test]
    async fn without_a_schema_uses_common_names() {
        let mut request = request();
        request.image.references = vec![vec![1, 2, 3]];

        let input = build(&ModelInputSchema::default(), &request, "image").await.unwrap();

        assert_eq!(Value::Object(input), json!({"prompt": "a cat", "image": "img:3", "duration": 5, "aspect_ratio": "16:9"}));

        // 没有 Schema 也没有首帧字段名时不接受首帧
        assert_eq!(build(&ModelInputSchema::default(), &request, "").await.unwrap_err().to_string(), "这个模型不接受首帧");
    }

    #[tokio::test]
    async fn follows_the_schema_with_refs_and_enums() {
        let schema = ModelInputSchema::from_openapi(
            &schemas(json!({
                "Input": {"properties": {
                    "prompt": {"type": "string"},
                    "start_image": {"type": "string"},
                    "seconds": {"allOf": [{"$ref": "#/components/schemas/Seconds"}]},
                    "aspect_ratio": {"enum": ["1:1", "9:16"]},
                    "resolution": {"anyOf": [{"$ref": "#/components/schemas/Resolution"}, {"type": "null"}]},
                    "audio": {"type": ["null", "boolean"]}
                }},
                "Seconds": {"type": "integer", "enum": [5, 10.0]},
                "Resolution": {"enum": ["480p", "720p"]}
            })),
            "Input",
        );

        let mut request = request();
        request.image.references = vec![vec![9]];

        let input = build(&schema, &request, "image").await.unwrap();

        // 比例不在枚举中不填，分辨率按不区分大小写匹配并取枚举原值
        assert_eq!(
            Value::Object(input),
            json!({"prompt": "a cat", "start_image": "img:1", "seconds": 5, "resolution": "720p", "audio": true})
        );

        request.duration = 10;
        assert_eq!(build(&schema, &request, "image").await.unwrap()["seconds"], json!(10));

        request.duration = 7;
        assert_eq!(build(&schema, &request, "image").await.unwrap_err().to_string(), "这个模型不支持 7 秒的视频");
    }

    #[tokio::test]
    async fn string_duration_and_s_suffix() {
        let schema = ModelInputSchema::from_openapi(
            &schemas(
                json!({"Input": {"properties": {"duration": {"type": "string"}, "ratio": {"type": "string"}, "sound": {"type": "string"}}}}),
            ),
            "Input",
        );

        let mut request = request();
        request.image.ratio = RATIO_AUTO.into();

        // 声音字段不是布尔时不填，比例为自动时不填
        assert_eq!(Value::Object(build(&schema, &request, "").await.unwrap()), json!({"prompt": "a cat", "duration": "5"}));

        let schema =
            ModelInputSchema::from_openapi(&schemas(json!({"Input": {"properties": {"duration": {"enum": ["5s", "10s"]}}}})), "Input");

        assert_eq!(build(&schema, &request, "").await.unwrap()["duration"], json!("5s"));
    }

    #[test]
    fn empty_or_broken_documents_give_an_empty_schema() {
        assert!(ModelInputSchema::from_openapi(&schemas(json!({})), "Input").properties.is_empty());
        assert!(ModelInputSchema::from_openapi(&schemas(json!({"Input": {"properties": {}}})), "Input").properties.is_empty());
        assert!(
            ModelInputSchema::from_openapi(&schemas(json!({"Input": {"properties": {"a": {"enum": "x"}}}})), "Input").properties.is_empty()
        );
        assert!(ModelInputSchema::from_openapi(&schemas(json!({"Input": null})), "Input").properties.is_empty());
        assert_eq!(ModelInputSchema::from_openapi(&schemas(json!({"Input": {"properties": {"a": null}}})), "Input").properties.len(), 1);
    }

    #[test]
    fn resolve_stops_after_four_levels() {
        let schema = ModelInputSchema::from_openapi(
            &schemas(json!({
                "Input": {"properties": {"duration": {"$ref": "#/A"}}},
                "A": {"$ref": "#/B"}, "B": {"$ref": "#/C"}, "C": {"$ref": "#/D"}, "D": {"$ref": "#/E"}, "E": {"type": "string"}
            })),
            "Input",
        );

        let (_, field) = schema.field(DURATION_FIELDS, "").unwrap();

        assert_eq!(field.type_name(), "");
    }
}
