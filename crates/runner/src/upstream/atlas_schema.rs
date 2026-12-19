//! Atlas Cloud 模型的输入规格：把规格转成本站的生成参数范围，并按生成请求与规格组装上游的请求体

use std::{collections::BTreeMap, sync::LazyLock};

use regex::Regex;
use serde_json::{Map, Number, Value};

use super::{
    AtlasBilling, Capabilities, Error, ImageRequest, InputField, ModelSpec, Result, VideoRequest,
    http::go_sprint,
    provider::MAX_DURATION,
    ratio::{COMMON_RATIOS, KNOWN_RATIOS, RATIO_AUTO, normalize_ratio, ratio_value, sort_ratios},
    video::{DRAFT_RESOLUTION, FINAL_RESOLUTION},
};

fn atlas_resolutions(kind: &str) -> &'static [&'static str] {
    match kind {
        "image" => &["1K", "2K", "4K"],
        "video" => &["480p", "540p", "720p", "768p", "1080p", "1440p", "2K", "4K"],
        _ => &[],
    }
}

/// 本站分辨率在官方规格里的其他写法，规格没有同名档位时按此顺序选用：超分档位优先取增强超分（`-esr`），其次普通超分（`-sr`）
fn resolution_aliases(resolution: &str) -> &'static [&'static str] {
    match resolution {
        "1440p" => &["1440p-esr", "1440p-sr"],
        "4K" => &["4k-esr", "4k-sr"],
        _ => &[],
    }
}

/// 各模型表示宽高比的字段，按此顺序选用第一个
const ATLAS_RATIO_FIELDS: &[&str] = &["aspect_ratio", "ratio"];

/// 参考图字段，首帧字段与普通参考图一样计数，按此顺序填写
const ATLAS_REFERENCE_FIELDS: &[&str] =
    &["images", "image_urls", "reference_images", "image", "image_url", "start_image_url", "first_frame_image"];

/// 尾帧字段，尾帧只写入这些字段
const ATLAS_END_FRAME_FIELDS: &[&str] = &["last_image", "end_image", "end_image_url", "last_frame_image"];

/// 参考视频字段，按此顺序填写
pub(crate) const ATLAS_VIDEO_FIELDS: &[&str] = &["videos", "reference_videos", "video_clips", "video", "video_url", "reference_video"];

/// 一次生成的参考视频上限
const MAX_ATLAS_VIDEOS: i32 = 3;

/// 参考音频字段，按此顺序填写；声音开关 `audio` 是布尔字段，不在其中
const ATLAS_AUDIO_FIELDS: &[&str] = &["reference_audios"];

/// 规格的时长字段没有写明上限与枚举时开放的最长秒数
const ATLAS_OPEN_DURATION: i32 = 30;

/// 按样片方式生成的开关参数，字段说明中写明补全样片的型号
const ATLAS_DRAFT_FIELD: &str = "draft";

/// 视频声音的开关参数，都按 `sound` 写入：`bgm` 是 Vidu 的背景音乐，单独出现时同样作为声音开关
const ATLAS_SOUND_FIELDS: &[&str] = &["generate_audio", "audio", "sound", "enable_audio", "bgm"];

/// 上游自带的提示词扩写开关，与直连通道一样一律关闭，提示词只由本站优化
const ATLAS_PROMPT_EXPANSION_FIELDS: &[&str] = &["prompt_extend", "enable_prompt_expansion", "prompt_expansion", "prompt_optimizer"];

/// Seedream 自动提示词优化的深度思考阶段，本站已优化过提示词时关闭
const ATLAS_THINKING_FIELD: &str = "thinking";

/// 参考视频原声的保留开关，关闭声音时一并关闭
const ATLAS_ORIGINAL_SOUND_FIELD: &str = "keep_original_sound";

/// 图片的背景与输出格式参数：背景可选 `transparent` 时支持透明背景，此时输出格式取规格支持的带透明通道的格式，其余图片在规格支持时一律要求 PNG
const ATLAS_BACKGROUND_FIELD: &str = "background";
const ATLAS_OUTPUT_FORMAT_FIELD: &str = "output_format";
const ATLAS_IMAGE_FORMAT: &str = "png";

/// 带透明通道的输出格式，按此顺序选用
const ATLAS_TRANSPARENT_FORMATS: &[&str] = &["png", "webp"];

/// 按预设名指定输出尺寸的参数，如 `landscape_16_9`、`portrait_3_4`、`square_hd`
const ATLAS_PRESET_FIELD: &str = "image_size";

/// 从样片参数的说明中取出补全样片的型号，如 `bytedance/seedance-2.5/draft-complete`
static DRAFT_COMPLETE_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9._-]+(?:/[A-Za-z0-9._-]+)*/draft-complete\b").unwrap());

/// 匹配尺寸预设名中的朝向与两个比例数字
static PRESET_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(landscape|portrait)_(\d{1,2})_(\d{1,2})$").unwrap());

/// 匹配尺寸说明中的取值范围，如 `Valid range: 512*512–2048*2048`
static SIZE_RANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{3,5})\s*[*x×]\s*(\d{3,5})\s*[–—~-]\s*(\d{3,5})\s*[*x×]\s*(\d{3,5})").unwrap());

/// 匹配尺寸说明中的总像素上限，如 `The product of width × height must not exceed 2,359,296`
static PIXEL_LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)not exceed\s+(\d[\d,]{5,})").unwrap());

/// 已上传到上游的参考文件地址
#[derive(Default)]
pub(crate) struct AtlasMedia {
    pub images: Vec<String>,
    pub end_frame: String,
    pub videos: Vec<String>,
    pub audios: Vec<String>,
}

/// 请求体中的取值：区分字符串、整数、布尔与字符串列表，规格校验按这些类型进行，规格枚举与默认值里的其他类型不校验
#[derive(Clone, Debug)]
enum Val {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<String>),
    Raw(Value),
}

impl Val {
    /// 规格枚举或默认值中的一项：字符串与布尔参与校验，数字等其余类型原样写入
    fn from_item(item: &Value) -> Val {
        match item {
            Value::String(text) => Val::Str(text.clone()),
            Value::Bool(flag) => Val::Bool(*flag),
            other => Val::Raw(other.clone()),
        }
    }

    fn into_json(self) -> Value {
        match self {
            Val::Str(text) => Value::String(text),
            Val::Int(number) => Value::Number(number.into()),
            Val::Bool(flag) => Value::Bool(flag),
            Val::List(items) => Value::Array(items.into_iter().map(Value::String).collect()),
            Val::Raw(value) => value,
        }
    }
}

/// 枚举项的文本：字符串原样返回，其余与 Go 的 `fmt.Sprint` 相同
fn enum_text(item: &Value) -> String {
    go_sprint(item)
}

/// 枚举项的数值，不是数字时为 `None`
fn enum_number(item: &Value) -> Option<f64> {
    match item {
        Value::Number(number) => number.as_f64(),
        other => go_sprint(other).parse().ok(),
    }
}

impl InputField {
    fn accepts_string(&self, value: &str) -> bool {
        self.enumeration.is_empty() || self.enumeration.iter().any(|item| enum_text(item).to_lowercase() == value.to_lowercase())
    }

    fn accepts_number(&self, value: f64) -> bool {
        if self.minimum.is_some_and(|minimum| value < minimum) || self.maximum.is_some_and(|maximum| value > maximum) {
            return false;
        }

        self.enumeration.is_empty() || self.enumeration.iter().any(|item| enum_number(item) == Some(value))
    }

    /// 枚举中与 `value` 相同（不分大小写）的一项，没有时为 `value` 本身
    fn string_value(&self, value: &str) -> Val {
        self.enumeration
            .iter()
            .find(|item| enum_text(item).to_lowercase() == value.to_lowercase())
            .map(Val::from_item)
            .unwrap_or_else(|| Val::Str(value.to_owned()))
    }

    /// 宽高比字段的取值，`auto` 按字段枚举写成 `auto` 或 `adaptive`
    fn ratio_option(&self, ratio: &str) -> Val {
        for item in &self.enumeration {
            let text = enum_text(item);

            if text == ratio || normalize_ratio(&text) == ratio {
                return Val::from_item(item);
            }
        }

        Val::Str(ratio.to_owned())
    }

    /// 尺寸的限制：单边上下限取字段的 `minimum` 与 `maximum`，没有时取说明中的取值范围；总像素上限取说明中写明的上限，没有时取取值范围的上界
    fn size_limits(&self) -> SizeLimits {
        let mut limits = SizeLimits { min_edge: self.minimum.unwrap_or(0.0), max_edge: self.maximum.unwrap_or(0.0), max_pixels: 0.0 };

        if let Some(captures) = SIZE_RANGE.captures(&self.description) {
            let values: Vec<f64> = (1..=4).map(|index| captures[index].parse().unwrap_or(0.0)).collect();

            if limits.min_edge == 0.0 {
                limits.min_edge = values[0].min(values[1]);
            }

            if limits.max_edge == 0.0 {
                limits.max_edge = values[2].max(values[3]);
            }

            limits.max_pixels = values[2] * values[3];
        }

        if let Some(captures) = PIXEL_LIMIT.captures(&self.description) {
            limits.max_pixels = captures[1].replace(',', "").parse().unwrap_or(0.0);
        }

        limits
    }
}

/// 可以任意填写的尺寸的限制，0 表示不限
struct SizeLimits {
    min_edge: f64,
    max_edge: f64,
    max_pixels: f64,
}

/// 尺寸预设的宽高比：`square` 与 `square_hd` 为 `1:1`，`landscape` 宽边在前、`portrait` 宽边在后，与预设名中数字的先后无关，无法识别时为空
fn preset_ratio(preset: &str) -> String {
    if preset == "square" || preset == "square_hd" {
        return "1:1".to_owned();
    }

    let Some(captures) = PRESET_PATTERN.captures(preset) else { return String::new() };

    let first: i64 = captures[2].parse().unwrap_or(0);
    let second: i64 = captures[3].parse().unwrap_or(0);
    let (mut long, mut short) = (first.max(second), first.min(second));

    if &captures[1] == "portrait" {
        std::mem::swap(&mut long, &mut short);
    }

    normalize_ratio(&format!("{long}:{short}"))
}

/// 计价分辨率的像素总量预算：1K 与 2K 按边长 1024 与 2048 的正方形计，4K 为 3840 x 2160，视频按 16:9 的短边折算
fn atlas_pixels(resolution: &str) -> f64 {
    match resolution {
        "2K" => return 2048.0 * 2048.0,
        "4K" => return 3840.0 * 2160.0,
        _ => {}
    }

    if let Some(value) = resolution.strip_suffix('p') {
        let edge: f64 = value.parse().unwrap_or(0.0);

        return edge * edge * 16.0 / 9.0;
    }

    1024.0 * 1024.0
}

/// 计价分辨率的像素总量须落在的区间：大于低一档的预算，不超过高一档的预算，没有相邻档位时为 0
fn atlas_tier_range(kind: &str, resolution: &str) -> (f64, f64) {
    let tiers = atlas_resolutions(kind);
    let index = tiers.iter().position(|tier| *tier == resolution);
    let (mut lower, mut upper) = (0.0, 0.0);

    if let Some(index) = index {
        if index > 0 {
            lower = atlas_pixels(tiers[index - 1]);
        }

        if index + 1 < tiers.len() {
            upper = atlas_pixels(tiers[index + 1]);
        }
    }

    (lower, upper)
}

fn atlas_dimensions(resolution: &str, ratio: &str) -> (i64, i64) {
    let pixels = atlas_pixels(resolution);
    let aspect = match ratio_value(ratio) {
        0.0 => 1.0,
        value => value,
    };

    ((((pixels * aspect).sqrt()) as i64) / 16 * 16, (((pixels / aspect).sqrt()) as i64) / 16 * 16)
}

fn atlas_pixel_resolution(kind: &str, pixels: i64) -> &'static str {
    if kind == "image" {
        return if pixels <= 1_782_579 {
            "1K"
        } else if pixels <= 7_130_316 {
            "2K"
        } else {
            "4K"
        };
    }

    let mut best = "";
    let mut closest = f64::INFINITY;

    for resolution in atlas_resolutions(kind) {
        let (width, height) = atlas_dimensions(resolution, "16:9");
        let difference = (pixels as f64 / (width * height) as f64).ln().abs();

        if difference < closest {
            best = resolution;
            closest = difference;
        }
    }

    best
}

impl ModelSpec {
    fn field(&self, name: &str) -> Option<&InputField> {
        self.input.properties.get(name)
    }

    /// 字段的类型，没有这个字段时为空
    fn field_type(&self, name: &str) -> &str {
        self.field(name).map(|field| field.kind.as_str()).unwrap_or("")
    }

    /// 本站分辨率在规格里对应的取值：没有分辨率字段时原样返回，有字段时依次匹配同名档位与别名，都不匹配时为 `None`
    fn resolution_option(&self, resolution: &str) -> Option<String> {
        let Some(field) = self.field("resolution") else { return Some(resolution.to_owned()) };

        std::iter::once(resolution)
            .chain(resolution_aliases(resolution).iter().copied())
            .find(|candidate| field.accepts_string(candidate))
            .map(|candidate| match field.string_value(candidate) {
                Val::Str(text) => text,
                Val::Bool(flag) => flag.to_string(),
                Val::Raw(value) => go_sprint(&value),
                Val::Int(number) => number.to_string(),
                Val::List(_) => String::new(),
            })
    }

    /// 规格能否输出透明背景：背景字段的枚举含 `transparent`，且没有输出格式字段或输出格式支持带透明通道的格式
    fn supports_transparent(&self) -> bool {
        let Some(background) = self.field(ATLAS_BACKGROUND_FIELD) else { return false };

        if !background.kind.is_empty() && background.kind != "string"
            || background.enumeration.is_empty()
            || !background.accepts_string("transparent")
        {
            return false;
        }

        if self.field(ATLAS_OUTPUT_FORMAT_FIELD).is_none() {
            return true;
        }

        !self.transparent_format().is_empty()
    }

    /// 透明背景要求的输出格式，规格没有输出格式字段或都不支持时为空
    fn transparent_format(&self) -> &'static str {
        let Some(field) = self.field(ATLAS_OUTPUT_FORMAT_FIELD) else { return "" };

        ATLAS_TRANSPARENT_FORMATS.iter().copied().find(|format| field.accepts_string(format)).unwrap_or("")
    }

    /// 汇总一组字段可填写的文件数量：必填字段计入最少数量，数组按 `maxItems` 计，未声明上限时按 16 计
    fn media_range(&self, names: &[&str]) -> (i32, i32) {
        let (mut minimum, mut maximum) = (0, 0);

        for name in names {
            let Some(field) = self.field(name) else { continue };

            let mut count = 1;
            let mut required = if self.input.required.iter().any(|item| item == name) { 1 } else { 0 };

            if field.kind == "array" {
                count = if field.max_items == 0 { 16 } else { field.max_items as i32 };

                if required > 0 {
                    required = required.max(field.min_items as i32);
                }
            }

            maximum += count;
            minimum += required;
        }

        (minimum, maximum)
    }

    /// 将每个模型的输入规格转成本站的生成参数范围
    pub fn resolve_capabilities(&mut self) -> Result<()> {
        if self.input.properties.is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 模型没有输入字段定义"));
        }

        let mut capabilities = Capabilities { sound: "off".to_owned(), ..Default::default() };
        let candidates = self.ratio_candidates();
        let has_size = self.field("size").is_some();

        for resolution in atlas_resolutions(&self.kind) {
            if self.resolution_option(resolution).is_none() {
                continue;
            }

            if !has_size
                && self.field_type("resolution").is_empty()
                && self.field_type("width").is_empty()
                && *resolution != "1K"
                && *resolution != "720p"
            {
                continue;
            }

            for ratio in &candidates {
                if has_size && self.size_value(resolution, ratio).is_empty() {
                    continue;
                }

                capabilities.ratios_by_resolution.entry((*resolution).to_owned()).or_default().push(ratio.clone());
                capabilities.ratios.push(ratio.clone());
            }

            if let Some(ratios) = capabilities.ratios_by_resolution.get_mut(*resolution)
                && !ratios.is_empty()
            {
                *ratios = sort_ratios(ratios);
                capabilities.resolutions.push((*resolution).to_owned());
            }
        }

        capabilities.ratios = sort_ratios(&capabilities.ratios);

        if capabilities.resolutions.is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 模型没有本站支持的分辨率与宽高比"));
        }

        let (minimum, maximum) = self.media_range(ATLAS_REFERENCE_FIELDS);
        capabilities.min_references = minimum;
        capabilities.max_references = maximum.min(16);

        if capabilities.min_references > capabilities.max_references {
            return Err(Error::msg("上游 Atlas Cloud 模型的参考图要求超出本站范围"));
        }

        if self.kind == "video" {
            let (minimum, maximum) = self.media_range(ATLAS_VIDEO_FIELDS);
            capabilities.min_videos = minimum;
            capabilities.max_videos = maximum.min(MAX_ATLAS_VIDEOS);
            capabilities.video_seconds = capabilities.max_videos > 0 && AtlasBilling::bills_video_seconds(self.billing.as_ref());

            let (required, frames) = self.media_range(ATLAS_END_FRAME_FIELDS);
            capabilities.end_frame = frames > 0;
            capabilities.end_frame_required = required > 0;

            if capabilities.min_videos > capabilities.max_videos {
                return Err(Error::msg("上游 Atlas Cloud 模型的参考视频要求超出本站范围"));
            }
        }

        if self.kind == "video" {
            let Some(field) = self.field("duration") else {
                return Err(Error::msg("上游 Atlas Cloud 视频模型须支持秒数参数"));
            };

            // 字段以上限或枚举写明取值范围时按范围开放
            let longest = if field.maximum.is_none() && field.enumeration.is_empty() { ATLAS_OPEN_DURATION } else { MAX_DURATION };

            capabilities.durations = (1..=longest).filter(|duration| field.accepts_number(*duration as f64)).collect();

            if capabilities.durations.is_empty() {
                return Err(Error::msg("上游 Atlas Cloud 模型没有本站支持的视频时长"));
            }

            for name in ATLAS_SOUND_FIELDS {
                if self.field_type(name) == "boolean" {
                    capabilities.sound = "optional".to_owned();

                    if let Some(field) = self.field(name)
                        && field.enumeration.len() == 1
                    {
                        match field.enumeration[0] {
                            Value::Bool(true) => capabilities.sound = "on".to_owned(),
                            Value::Bool(false) => capabilities.sound = "off".to_owned(),
                            _ => {}
                        }
                    }

                    break;
                }
            }

            // 样片按样片分辨率出片、补全为正式分辨率，两档都在规格内且说明中写明了补全型号时开放
            self.draft_complete = String::new();

            if self.field_type(ATLAS_DRAFT_FIELD) == "boolean"
                && capabilities.resolutions.iter().any(|item| item == DRAFT_RESOLUTION)
                && capabilities.resolutions.iter().any(|item| item == FINAL_RESOLUTION)
            {
                let description = self.field(ATLAS_DRAFT_FIELD).map(|field| field.description.as_str()).unwrap_or("");

                self.draft_complete = DRAFT_COMPLETE_PATTERN.find(description).map(|found| found.as_str().to_owned()).unwrap_or_default();
            }

            capabilities.draft = !self.draft_complete.is_empty();
        } else {
            capabilities.sound = String::new();
            capabilities.transparent = self.supports_transparent();
        }

        self.capabilities = capabilities;

        // 必填的专属参数须有官方默认值或能从生成请求填写
        let capabilities = &self.capabilities;
        let first = capabilities.resolutions[0].clone();
        let sample = ImageRequest {
            prompt: "A landscape".to_owned(),
            ratio: capabilities.ratios_by_resolution[&first][0].clone(),
            resolution: first,
            reference_count: capabilities.min_references as usize,
            has_end_frame: capabilities.end_frame_required,
            video_count: capabilities.min_videos as usize,
            ..Default::default()
        };

        let request = VideoRequest {
            image: sample,
            duration: capabilities.durations.first().copied().unwrap_or(0),
            sound: capabilities.sound == "on",
            draft: false,
        };

        self.sample_payload(&request)?;

        Ok(())
    }

    /// 按生成参数组装请求，参考图、尾帧、参考视频与参考音频按请求中的数量以占位地址填写，用于核验规格与对照报价
    pub fn sample_payload(&self, request: &VideoRequest) -> Result<Value> {
        let image = &request.image;
        let media = AtlasMedia {
            images: vec!["https://example.com/reference.png".to_owned(); image.reference_count],
            end_frame: if image.has_end_frame { "https://example.com/end.png".to_owned() } else { String::new() },
            videos: vec!["https://example.com/reference.mp4".to_owned(); image.video_count],
            audios: vec!["https://example.com/reference.mp3".to_owned(); image.audio_count],
        };

        self.payload(request, &media)
    }

    /// 官方的质量档位，`auto` 由上游自行决定、没有固定报价，不作为可选档位
    pub fn qualities(spec: Option<&ModelSpec>) -> Vec<String> {
        let Some(spec) = spec else { return Vec::new() };
        let Some(field) = spec.field("quality") else { return Vec::new() };

        if !field.kind.is_empty() && field.kind != "string" {
            return Vec::new();
        }

        let mut qualities: Vec<String> = Vec::new();

        for value in &field.enumeration {
            let quality = enum_text(value);

            if !quality.is_empty() && !quality.eq_ignore_ascii_case("auto") && !qualities.contains(&quality) {
                qualities.push(quality);
            }
        }

        qualities
    }

    /// 模型接收宽高比的字段名，字段须为字符串，有枚举时至少有一项是比例或 `auto`、`adaptive`
    fn ratio_field(&self) -> &'static str {
        for name in ATLAS_RATIO_FIELDS {
            let Some(field) = self.field(name) else { continue };

            if !field.kind.is_empty() && field.kind != "string" {
                continue;
            }

            if field.enumeration.is_empty() || field.enumeration.iter().any(|item| !normalize_ratio(&enum_text(item)).is_empty()) {
                return name;
            }
        }

        ""
    }

    /// 模型可选的宽高比：宽高比字段有枚举时取其中的比例，`auto` 与 `adaptive` 记为 `auto`，没有枚举时取常用比例；
    /// 没有宽高比字段时，尺寸有枚举的按已知比例匹配尺寸，尺寸或宽高可以任意指定的取常用比例，尺寸预设取各预设的比例，都没有时输出比例由模型决定
    fn ratio_candidates(&self) -> Vec<String> {
        let common = || COMMON_RATIOS.iter().map(|ratio| (*ratio).to_owned()).collect::<Vec<_>>();
        let name = self.ratio_field();

        if !name.is_empty() {
            let field = self.field(name).unwrap();

            if field.enumeration.is_empty() {
                return common();
            }

            return field.enumeration.iter().map(|item| normalize_ratio(&enum_text(item))).filter(|ratio| !ratio.is_empty()).collect();
        }

        if let Some(size) = self.field("size") {
            return if size.enumeration.is_empty() { common() } else { KNOWN_RATIOS.iter().map(|ratio| (*ratio).to_owned()).collect() };
        }

        let ratios: Vec<String> = self
            .field(ATLAS_PRESET_FIELD)
            .map(|field| field.enumeration.iter().map(|item| preset_ratio(&enum_text(item))).filter(|ratio| !ratio.is_empty()).collect())
            .unwrap_or_default();

        if !ratios.is_empty() {
            return sort_ratios(&ratios);
        }

        if !self.field_type("width").is_empty() {
            return common();
        }

        vec![RATIO_AUTO.to_owned()]
    }

    /// 与比例匹配的尺寸预设，只用于没有宽高比与尺寸字段的模型；同一比例有多个预设时取 `_hd` 结尾的高清预设
    fn image_preset(&self, ratio: &str) -> String {
        if self.field("size").is_some() || !self.ratio_field().is_empty() {
            return String::new();
        }

        let mut preset = String::new();

        if let Some(field) = self.field(ATLAS_PRESET_FIELD) {
            for item in &field.enumeration {
                let value = enum_text(item);

                if preset_ratio(&value) == ratio && (preset.is_empty() || value.ends_with("_hd")) {
                    preset = value;
                }
            }
        }

        preset
    }

    /// 按请求与已上传的参考文件组装上游的请求体
    pub(crate) fn payload(&self, request: &VideoRequest, media: &AtlasMedia) -> Result<Value> {
        let image = &request.image;
        let mut payload: BTreeMap<String, Val> = BTreeMap::new();

        payload.insert("model".to_owned(), Val::Str(self.model.clone()));

        let Some(resolution) = self.resolution_option(&image.resolution) else {
            return Err(Error::Message(format!("上游 Atlas Cloud 模型不支持分辨率 {}", image.resolution)));
        };

        let (width, height) = atlas_dimensions(&image.resolution, &image.ratio);
        let mut values: BTreeMap<String, Val> = BTreeMap::new();

        for (name, value) in [
            ("prompt", Val::Str(image.prompt.clone())),
            ("resolution", Val::Str(resolution)),
            ("size", Val::Str(self.size_value(&image.resolution, &image.ratio))),
            ("width", Val::Int(width)),
            ("height", Val::Int(height)),
            ("duration", Val::Int(request.duration as i64)),
            ("num_images", Val::Int(1)),
            ("num_outputs", Val::Int(1)),
            ("n", Val::Int(1)),
            ("enable_base64_output", Val::Bool(false)),
            ("enable_sync_mode", Val::Bool(false)),
        ] {
            values.insert(name.to_owned(), value);
        }

        if !image.quality.is_empty() {
            values.insert("quality".to_owned(), Val::Str(image.quality.clone()));
        }

        if request.draft {
            if self.draft_complete.is_empty() {
                return Err(Error::msg("上游 Atlas Cloud 模型不支持样片"));
            }

            values.insert(ATLAS_DRAFT_FIELD.to_owned(), Val::Bool(true));
        }

        // 透明背景按规格写入背景参数，输出格式改为带透明通道的格式；不要求透明时图片在规格支持时要求 PNG，规格没有输出格式字段时由上游决定
        if image.transparent {
            if !self.supports_transparent() {
                return Err(Error::msg("上游 Atlas Cloud 模型不支持透明背景"));
            }

            values.insert(ATLAS_BACKGROUND_FIELD.to_owned(), Val::Str("transparent".to_owned()));

            let format = self.transparent_format();

            if !format.is_empty() {
                values.insert(ATLAS_OUTPUT_FORMAT_FIELD.to_owned(), Val::Str(format.to_owned()));
            }
        } else if self.kind == "image"
            && self.field(ATLAS_OUTPUT_FORMAT_FIELD).is_some_and(|field| field.accepts_string(ATLAS_IMAGE_FORMAT))
        {
            values.insert(ATLAS_OUTPUT_FORMAT_FIELD.to_owned(), Val::Str(ATLAS_IMAGE_FORMAT.to_owned()));
        }

        let ratio_field = self.ratio_field();

        if !ratio_field.is_empty() {
            values.insert(ratio_field.to_owned(), self.field(ratio_field).unwrap().ratio_option(&image.ratio));
        }

        let preset = self.image_preset(&image.ratio);

        if !preset.is_empty() {
            values.insert(ATLAS_PRESET_FIELD.to_owned(), Val::Str(preset));
        }

        for (name, field) in &self.input.properties {
            let Some(value) = values.remove(name) else { continue };

            let value = match value {
                Val::Str(text) => field.string_value(&text),
                other if field.kind == "string" => Val::Str(match other {
                    Val::Int(number) => number.to_string(),
                    Val::Bool(flag) => flag.to_string(),
                    Val::Raw(raw) => go_sprint(&raw),
                    Val::List(items) => format!("[{}]", items.join(" ")),
                    Val::Str(text) => text,
                }),
                other => other,
            };

            payload.insert(name.clone(), value);
        }

        for name in ATLAS_SOUND_FIELDS {
            if self.field_type(name) == "boolean" {
                payload.insert((*name).to_owned(), Val::Bool(request.sound));
            }
        }

        if self.field_type(ATLAS_ORIGINAL_SOUND_FIELD) == "boolean" && !request.sound {
            payload.insert(ATLAS_ORIGINAL_SOUND_FIELD.to_owned(), Val::Bool(false));
        }

        for name in ATLAS_PROMPT_EXPANSION_FIELDS {
            if self.field_type(name) == "boolean" {
                payload.insert((*name).to_owned(), Val::Bool(false));
            }
        }

        if let Some(field) = self.field(ATLAS_THINKING_FIELD)
            && image.enhanced
            && field.accepts_string("disabled")
            && !field.enumeration.is_empty()
        {
            payload.insert(ATLAS_THINKING_FIELD.to_owned(), field.string_value("disabled"));
        }

        let end_frame: Vec<String> = if media.end_frame.is_empty() { Vec::new() } else { vec![media.end_frame.clone()] };

        if !self.fill(&mut payload, ATLAS_REFERENCE_FIELDS, &media.images).is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 模型不支持当前参考图数量"));
        }

        if !self.fill(&mut payload, ATLAS_END_FRAME_FIELDS, &end_frame).is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 模型不支持尾帧"));
        }

        if !self.fill(&mut payload, ATLAS_VIDEO_FIELDS, &media.videos).is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 模型不支持当前参考视频数量"));
        }

        if !self.fill(&mut payload, ATLAS_AUDIO_FIELDS, &media.audios).is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 模型不支持当前参考音频数量"));
        }

        for name in &self.input.required {
            if payload.contains_key(name) {
                continue;
            }

            match self.field(name).and_then(|field| field.default.as_ref()) {
                Some(default) => {
                    payload.insert(name.clone(), Val::from_item(default));
                }
                None => return Err(Error::Message(format!("上游 Atlas Cloud 模型的必填参数 {name} 未配置"))),
            }
        }

        for (name, value) in &payload {
            let Some(field) = self.field(name) else { continue };
            let mismatch = || Error::Message(format!("上游 Atlas Cloud 参数 {name} 不符合模型规格"));

            match value {
                Val::Str(text) => {
                    let length = text.chars().count();

                    if !field.kind.is_empty() && field.kind != "string"
                        || !field.accepts_string(text)
                        || length < field.min_length
                        || field.max_length > 0 && length > field.max_length
                    {
                        return Err(mismatch());
                    }
                }
                Val::Int(number) => {
                    if !field.kind.is_empty() && field.kind != "integer" && field.kind != "number" || !field.accepts_number(*number as f64)
                    {
                        return Err(mismatch());
                    }
                }
                Val::Bool(flag) => {
                    if field.kind != "boolean" || !field.enumeration.is_empty() && !field.enumeration.contains(&Value::Bool(*flag)) {
                        return Err(mismatch());
                    }
                }
                Val::List(items) => {
                    if field.kind != "array" || items.len() < field.min_items || field.max_items > 0 && items.len() > field.max_items {
                        return Err(mismatch());
                    }
                }
                Val::Raw(_) => {}
            }
        }

        Ok(Value::Object(payload.into_iter().map(|(name, value)| (name, value.into_json())).collect::<Map<_, _>>()))
    }

    /// 按字段顺序填写文件地址：单值字段填一个，数组字段按 `maxItems` 填写，返回没有字段可填的地址
    fn fill(&self, payload: &mut BTreeMap<String, Val>, names: &[&str], values: &[String]) -> Vec<String> {
        let mut remaining = values;

        for name in names {
            let Some(field) = self.field(name) else { continue };

            if remaining.is_empty() {
                continue;
            }

            let mut count = 1;

            if field.kind == "array" {
                count = remaining.len();

                if field.max_items > 0 {
                    count = count.min(field.max_items);
                }

                payload.insert((*name).to_owned(), Val::List(remaining[..count].to_vec()));
            } else {
                payload.insert((*name).to_owned(), Val::Str(remaining[0].clone()));
            }

            remaining = &remaining[count..];
        }

        remaining.to_vec()
    }

    /// 选择与计价分辨率及比例匹配的官方像素尺寸，`auto` 只能配合按分辨率档位取值的尺寸
    fn size_value(&self, resolution: &str, ratio: &str) -> String {
        let default = InputField::default();
        let field = self.field("size").unwrap_or(&default);
        let tiered = field.enumeration.iter().any(|item| enum_text(item).eq_ignore_ascii_case(resolution));

        if ratio == RATIO_AUTO && !tiered {
            return String::new();
        }

        if field.enumeration.is_empty() {
            let Some((width, height)) = self.free_size(resolution, ratio) else { return String::new() };
            let default = field.default.as_ref().map(go_sprint).unwrap_or_else(|| "<nil>".to_owned());
            let separator = if default.contains('*') { "*" } else { "x" };

            return format!("{width}{separator}{height}");
        }

        // 尺寸按分辨率档位取值时，没有宽高比字段的模型按官方规则输出方图
        if tiered {
            if ratio != "1:1" && self.ratio_field().is_empty() {
                return String::new();
            }

            return match field.string_value(resolution) {
                Val::Str(text) => text,
                Val::Bool(flag) => flag.to_string(),
                Val::Raw(value) => go_sprint(&value),
                _ => String::new(),
            };
        }

        let target = ratio_value(ratio);
        let mut best = String::new();
        let mut closest = f64::INFINITY;

        for item in &field.enumeration {
            let value = enum_text(item);
            let parts: Vec<&str> = value.split(['x', '*']).filter(|part| !part.is_empty()).collect();

            if parts.len() != 2 {
                continue;
            }

            let Ok(width) = parts[0].parse::<i64>() else { continue };
            if width <= 0 {
                continue;
            }

            let Ok(height) = parts[1].parse::<i64>() else { continue };
            if height <= 0 || atlas_pixel_resolution(&self.kind, width * height) != resolution {
                continue;
            }

            let difference = (width as f64 / height as f64 / target - 1.0).abs();

            if difference <= 0.03 && difference < closest {
                best = value;
                closest = difference;
            }
        }

        best
    }

    /// 按计价分辨率与比例算出可以任意填写的尺寸：像素总量取该档的预算，超出单边或总像素上限时等比缩小，短边不足下限时等比放大，宽高取 16 的倍数
    /// 结果超出上限、比例相差超过 3%，或像素总量不在低一档与高一档的预算之间时，这一组合不可用
    fn free_size(&self, resolution: &str, ratio: &str) -> Option<(i64, i64)> {
        let aspect = ratio_value(ratio);

        if aspect == 0.0 {
            return None;
        }

        let limits =
            self.field("size").map(InputField::size_limits).unwrap_or(SizeLimits { min_edge: 0.0, max_edge: 0.0, max_pixels: 0.0 });
        let pixels = atlas_pixels(resolution).min(if limits.max_pixels == 0.0 { f64::INFINITY } else { limits.max_pixels });
        let (mut across, mut down) = ((pixels * aspect).sqrt(), (pixels / aspect).sqrt());

        let longest = across.max(down);

        if limits.max_edge > 0.0 && longest > limits.max_edge {
            across = across * limits.max_edge / longest;
            down = down * limits.max_edge / longest;
        }

        let shortest = across.min(down);

        if shortest < limits.min_edge {
            across = across * limits.min_edge / shortest;
            down = down * limits.min_edge / shortest;
        }

        let snap = |edge: f64| ((edge as i64) / 16 * 16).max((limits.min_edge / 16.0).ceil() as i64 * 16);
        let (width, height) = (snap(across), snap(down));
        let area = (width * height) as f64;

        if limits.max_edge > 0.0 && width.max(height) as f64 > limits.max_edge || limits.max_pixels > 0.0 && area > limits.max_pixels {
            return None;
        }

        if (width as f64 / height as f64 / aspect - 1.0).abs() > 0.03 {
            return None;
        }

        let (lower, upper) = atlas_tier_range(&self.kind, resolution);

        (area > lower && (upper == 0.0 || area <= upper)).then_some((width, height))
    }
}

/// 把整数写成 JSON 数字的便捷函数
#[allow(dead_code)]
fn number(value: i64) -> Value {
    Value::Number(Number::from(value))
}

#[cfg(test)]
const SPEC1: &str = r#"{"model": "bytedance/seedance", "name": "Seedance", "kind": "video", "capabilities": {"draft": true, "endFrame": true, "ratiosByResolution": {"1080p": ["16:9", "1:1", "9:16", "auto"], "480p": ["16:9", "1:1", "9:16", "auto"], "720p": ["16:9", "1:1", "9:16", "auto"]}, "ratios": ["16:9", "1:1", "9:16", "auto"], "resolutions": ["480p", "720p", "1080p"], "durations": [5, 10], "maxReferences": 1, "sound": "optional"}, "input": {"properties": {"aspect_ratio": {"type": "string", "enum": ["16:9", "9:16", "1:1", "adaptive"]}, "draft": {"type": "boolean", "description": "Use bytedance/seedance-2.5/draft-complete to finish"}, "duration": {"type": "integer", "enum": [5, 10]}, "generate_audio": {"type": "boolean"}, "image": {"type": "string"}, "last_image": {"type": "string"}, "prompt": {"type": "string", "maxLength": 2000}, "prompt_extend": {"type": "boolean"}, "resolution": {"type": "string", "enum": ["480p", "720p", "1080p"]}, "seed": {"type": "integer", "default": -1}}, "required": ["prompt", "seed"]}, "draftComplete": "bytedance/seedance-2.5/draft-complete"}"#;

#[cfg(test)]
const PAY1: &str = r#"{"aspect_ratio": "adaptive", "duration": 5, "generate_audio": true, "image": "https://x/a.png", "last_image": "https://x/e.png", "model": "bytedance/seedance", "prompt": "a cat", "prompt_extend": false, "resolution": "720p", "seed": -1}"#;

#[cfg(test)]
const PAY3: &str = r#"{"aspect_ratio": "9:16", "draft": true, "duration": 10, "generate_audio": false, "model": "bytedance/seedance", "prompt": "a cat", "prompt_extend": false, "resolution": "480p", "seed": -1}"#;

#[cfg(test)]
const SPEC2: &str = r#"{"model": "openai/gpt-image", "name": "GPT", "kind": "image", "capabilities": {"transparent": true, "ratiosByResolution": {"1K": ["21:9", "16:9", "3:2", "4:3", "5:4", "1:1", "4:5", "3:4", "2:3", "9:16", "9:21"], "2K": ["21:9", "16:9", "3:2", "4:3", "5:4", "1:1", "4:5", "3:4", "2:3", "9:16", "9:21"]}, "ratios": ["21:9", "16:9", "3:2", "4:3", "5:4", "1:1", "4:5", "3:4", "2:3", "9:16", "9:21"], "resolutions": ["1K", "2K"], "maxReferences": 3}, "input": {"properties": {"background": {"type": "string", "enum": ["auto", "transparent", "opaque"]}, "images": {"type": "array", "maxItems": 3}, "num_images": {"type": "integer", "minimum": 1, "maximum": 4}, "output_format": {"type": "string", "enum": ["png", "jpeg", "webp"]}, "prompt": {"type": "string"}, "quality": {"type": "string", "enum": ["low", "medium", "high", "auto"]}, "size": {"type": "string", "description": "Valid range: 512*512–2048*2048. The product of width × height must not exceed 2,359,296", "default": "1024*1024", "minimum": 512, "maximum": 2048}, "thinking": {"type": "string", "enum": ["enabled", "disabled"]}}, "required": ["prompt"]}}"#;

#[cfg(test)]
const SPEC3: &str = r#"{"model": "fal/x", "name": "X", "kind": "image", "capabilities": {"ratiosByResolution": {"1K": ["16:9", "4:3", "1:1", "3:4", "9:16"]}, "ratios": ["16:9", "4:3", "1:1", "3:4", "9:16"], "resolutions": ["1K"], "maxReferences": 0}, "input": {"properties": {"image_size": {"type": "string", "enum": ["square_hd", "square", "landscape_16_9", "portrait_9_16", "landscape_4_3", "portrait_3_4", "portrait_4_3"]}, "prompt": {"type": "string"}}, "required": ["prompt"]}}"#;

#[cfg(test)]
const PAYP: &str = r#"{"image_size": "portrait_3_4", "model": "fal/x", "prompt": "x"}"#;

#[cfg(test)]
const PAYI_1K_11: &str = r#"{"images": ["u1", "u2"], "model": "openai/gpt-image", "num_images": 1, "output_format": "png", "prompt": "x", "quality": "high", "size": "1024*1024"}"#;

#[cfg(test)]
const PAYI_2K_169: &str = r#"{"background": "transparent", "images": ["u1", "u2"], "model": "openai/gpt-image", "num_images": 1, "output_format": "png", "prompt": "x", "size": "2048*1152", "thinking": "disabled"}"#;

#[cfg(test)]
const PAYI_4K_169: &str =
    r#"{"images": ["u1", "u2"], "model": "openai/gpt-image", "num_images": 1, "output_format": "png", "prompt": "x", "size": ""}"#;

#[cfg(test)]
const PAYI_1K_34: &str = r#"{"images": ["u1", "u2"], "model": "openai/gpt-image", "num_images": 1, "output_format": "png", "prompt": "x", "quality": "auto", "size": "880*1168", "thinking": "disabled"}"#;

#[cfg(test)]
mod tests {
    //! 期望值由旧执行器的 Go 实现（`internal/upstream`）在同样的规格与请求下生成

    use crate::upstream::new_model_spec;
    use serde_json::{Value, json};

    use super::*;

    fn input(source: &str) -> super::super::InputSchema {
        serde_json::from_str(source).unwrap()
    }

    const VIDEO: &str = r#"{"properties":{
        "prompt":{"type":"string","maxLength":2000},
        "image":{"type":"string"},
        "last_image":{"type":"string"},
        "duration":{"type":"integer","enum":[5,10]},
        "resolution":{"type":"string","enum":["480p","720p","1080p"]},
        "aspect_ratio":{"type":"string","enum":["16:9","9:16","1:1","adaptive"]},
        "generate_audio":{"type":"boolean"},
        "prompt_extend":{"type":"boolean"},
        "draft":{"type":"boolean","description":"Use bytedance/seedance-2.5/draft-complete to finish"},
        "seed":{"type":"integer","default":-1}
    },"required":["prompt","seed"]}"#;

    const IMAGE: &str = r#"{"properties":{
        "prompt":{"type":"string"},
        "size":{"type":"string","description":"Valid range: 512*512–2048*2048. The product of width × height must not exceed 2,359,296","minimum":512,"maximum":2048,"default":"1024*1024"},
        "output_format":{"type":"string","enum":["png","jpeg","webp"]},
        "background":{"type":"string","enum":["auto","transparent","opaque"]},
        "quality":{"type":"string","enum":["low","medium","high","auto"]},
        "images":{"type":"array","maxItems":3},
        "thinking":{"type":"string","enum":["enabled","disabled"]},
        "num_images":{"type":"integer","minimum":1,"maximum":4}
    },"required":["prompt"]}"#;

    const PRESET: &str = r#"{"properties":{"prompt":{"type":"string"},"image_size":{"type":"string","enum":["square_hd","square","landscape_16_9","portrait_9_16","landscape_4_3","portrait_3_4","portrait_4_3"]}},"required":["prompt"]}"#;

    fn video_request(ratio: &str, resolution: &str, duration: i32) -> VideoRequest {
        VideoRequest {
            image: ImageRequest { prompt: "a cat".into(), ratio: ratio.into(), resolution: resolution.into(), ..Default::default() },
            duration,
            ..Default::default()
        }
    }

    fn image_request(ratio: &str, resolution: &str, transparent: bool, enhanced: bool, quality: &str) -> VideoRequest {
        VideoRequest {
            image: ImageRequest {
                prompt: "x".into(),
                ratio: ratio.into(),
                resolution: resolution.into(),
                transparent,
                enhanced,
                quality: quality.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn json_of(source: &str) -> Value {
        serde_json::from_str(source).unwrap()
    }

    #[test]
    fn video_spec_resolves_like_go() {
        let spec = new_model_spec("bytedance/seedance", "Seedance", "video", None, input(VIDEO), None).unwrap();

        assert_eq!(serde_json::to_value(&spec).unwrap(), json_of(SPEC1));
    }

    #[test]
    fn video_payloads_match_go() {
        let spec = new_model_spec("bytedance/seedance", "Seedance", "video", None, input(VIDEO), None).unwrap();

        let mut request = video_request("auto", "720p", 5);
        request.sound = true;
        request.image.reference_count = 1;
        let media = AtlasMedia { images: vec!["https://x/a.png".into()], end_frame: "https://x/e.png".into(), ..Default::default() };
        assert_eq!(spec.payload(&request, &media).unwrap(), json_of(PAY1));

        let error = spec.payload(&video_request("16:9", "1080p", 7), &AtlasMedia::default()).unwrap_err();
        assert_eq!(error.to_string(), "上游 Atlas Cloud 参数 duration 不符合模型规格");

        let mut draft = video_request("9:16", "480p", 10);
        draft.draft = true;
        assert_eq!(spec.payload(&draft, &AtlasMedia::default()).unwrap(), json_of(PAY3));
    }

    #[test]
    fn image_spec_and_payloads_match_go() {
        let spec = new_model_spec("openai/gpt-image", "GPT", "image", None, input(IMAGE), None).unwrap();
        assert_eq!(serde_json::to_value(&spec).unwrap(), json_of(SPEC2));

        let media = AtlasMedia { images: vec!["u1".into(), "u2".into()], ..Default::default() };
        let cases = [
            (image_request("1:1", "1K", false, false, "high"), PAYI_1K_11),
            (image_request("16:9", "2K", true, true, ""), PAYI_2K_169),
            (image_request("16:9", "4K", false, false, ""), PAYI_4K_169),
            (image_request("3:4", "1K", false, true, "auto"), PAYI_1K_34),
        ];

        for (request, expected) in cases {
            assert_eq!(spec.payload(&request, &media).unwrap(), json_of(expected), "{}x{}", request.image.resolution, request.image.ratio);
        }
    }

    #[test]
    fn preset_sizes_match_go() {
        let spec = new_model_spec("fal/x", "X", "image", None, input(PRESET), None).unwrap();
        assert_eq!(serde_json::to_value(&spec).unwrap(), json_of(SPEC3));

        assert_eq!(spec.payload(&image_request("3:4", "1K", false, false, ""), &AtlasMedia::default()).unwrap(), json_of(PAYP));
    }

    #[test]
    fn rejects_unsupported_requests() {
        let spec = new_model_spec("fal/x", "X", "image", None, input(PRESET), None).unwrap();
        let mut request = image_request("1:1", "1K", true, false, "");

        assert_eq!(spec.payload(&request, &AtlasMedia::default()).unwrap_err().to_string(), "上游 Atlas Cloud 模型不支持透明背景");

        request.image.transparent = false;
        let media = AtlasMedia { images: vec!["u".into()], ..Default::default() };
        assert_eq!(spec.payload(&request, &media).unwrap_err().to_string(), "上游 Atlas Cloud 模型不支持当前参考图数量");

        request.image.resolution = "8K".into();
        let spec = new_model_spec("m", "M", "video", None, input(VIDEO), None).unwrap();
        assert_eq!(spec.payload(&request, &AtlasMedia::default()).unwrap_err().to_string(), "上游 Atlas Cloud 模型不支持分辨率 8K");

        let _ = json!(null);
    }
}
