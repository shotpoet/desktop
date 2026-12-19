//! 本地任务的数据格式：云端为自带渠道的产物组装好请求，客户端认领后由本地执行器直连上游，结果写入本机目录，再回报元数据、预览图与抽帧；
//! 字段名与旧执行器（`internal/localrun`）的 JSON 完全一致

use serde::{Deserialize, Serialize};

use crate::upstream::{ModelSpec, Task as UpstreamTask};

/// 本地任务接口的协议版本，认领时客户端带上自己支持的版本，不一致时不下发任务；数据格式不兼容时加一
pub const PROTOCOL: u32 = 3;

/// 参考文件在本机时的写法前缀，后接资产标识：客户端按本机索引找到文件交给执行器，不经签名地址
pub const LOCAL_PREFIX: &str = "local:";

/// 抽帧的参数与 Agent 查看和评审视频时的截帧一致：从第一帧起每 `FRAME_INTERVAL` 秒一帧，至多 `MAX_FRAMES` 帧，长边 `FRAME_EDGE`
pub const FRAME_INTERVAL: u32 = 3;
pub const MAX_FRAMES: usize = 5;
pub const FRAME_EDGE: u32 = 1024;

/// 本机产物上传到云端的预览图的长边上限，预览图为 JPEG，视频为封面
pub const PREVIEW_EDGE: u32 = 2048;

fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn is_zero_f64(value: &f64) -> bool {
    *value == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 本机执行所用的上游：`key` 是账户自带渠道的标识，客户端按它取出本机保存的凭证；
/// 供应商与地址取自自带渠道，上游模型与规格取自平台为这次请求选用的路由，渠道另填了上游模型时以它为准
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Channel {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default, rename = "baseUrl")]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<ModelSpec>,
}

/// 云端组装好的生成请求：提示词已拼好标注说明与比例，尺寸已按比例与分辨率算好，与云端执行的请求一致；
/// 参考图、尾帧、参考视频与参考音频为这次生成自己的文件的存储键，认领时换成签名地址；本机文件写作 `LOCAL_PREFIX` 加资产标识，认领时原样下发
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Payload {
    #[serde(default)]
    pub channel: Channel,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub enhanced: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub transparent: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub width: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub height: i32,
    #[serde(default)]
    pub ratio: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quality: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub duration: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sound: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
    #[serde(default, rename = "endFrame", skip_serializing_if = "String::is_empty")]
    pub end_frame: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub videos: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audios: Vec<String>,
}

/// 认领时签发的参考文件地址，顺序与 `Payload` 中的存储键一致，有效期 15 分钟；本机文件保持 `LOCAL_PREFIX` 加资产标识
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Files {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
    #[serde(default, rename = "endFrame", skip_serializing_if = "String::is_empty")]
    pub end_frame: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub videos: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audios: Vec<String>,
}

/// 客户端认领到的一项任务：`asset` 是产物的标识，即本机文件协议 `shotpoet-local://<资产标识>` 中的标识；
/// `project` 是 Agent 项目的名称，客户端据此在根目录下分项目存放；`upstream` 不为空时上游已受理，客户端按它接着等待结果，不重复提交
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Task {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub asset: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub payload: Payload,
    #[serde(default)]
    pub files: Files,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamTask>,
}

/// 客户端回报的执行结果：失败时只带 `error`（已去掉凭证），成功时带产物的尺寸、帧率、时长与大小；
/// `missing` 表示失败是因为执行的设备找不到引用的本机参考文件，只由客户端设置；
/// `elapsed` 是从认领到拿到结果的耗时，单位为毫秒；`draft_id` 是样片在上游的任务标识
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Result {
    #[serde(default)]
    pub succeeded: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub width: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub height: i32,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub fps: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub size: u64,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub elapsed: i32,
    #[serde(default, rename = "draftId", skip_serializing_if = "String::is_empty")]
    pub draft_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_roundtrip_matches_go_field_names() {
        let source = r#"{"channel":{"key":"c1","provider":"ark","baseUrl":"https://x","model":"m"},"kind":"video","prompt":"p","ratio":"16:9","resolution":"720p","duration":5,"sound":true,"references":["a"],"endFrame":"b"}"#;
        let payload: Payload = serde_json::from_str(source).unwrap();

        assert_eq!(payload.channel.base_url, "https://x");
        assert_eq!(payload.end_frame, "b");
        assert_eq!(serde_json::to_string(&payload).unwrap(), source);
    }

    #[test]
    fn result_omits_zero_fields() {
        let result = Result { succeeded: true, width: 10, draft_id: "d".into(), ..Default::default() };

        assert_eq!(serde_json::to_string(&result).unwrap(), r#"{"succeeded":true,"width":10,"draftId":"d"}"#);
    }
}
