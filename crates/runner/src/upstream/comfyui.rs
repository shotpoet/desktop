//! ComfyUI 的视频生成：执行用户导出的 API 格式工作流，有参考图时先经 `POST /upload/image` 上传第一张作为首帧，
//! 把工作流里的占位值换成这次请求的参数后经 `POST /prompt` 提交，受理后轮询 `GET /history/<任务>`，完成后经 `GET /view` 下载输出的 MP4

use std::{io::Cursor, sync::LazyLock};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use reqwest::multipart;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    Channel, Ctx, Error, Result, Task, VideoRequest, VideoResult,
    atlascloud::MAX_MODELS_RESPONSE,
    http::{client, go_sprint, media_type},
    ratio::ratio_value,
    task::{decode_task_id, new_task, wait_poll},
};

/// 工作流里没有帧率输入时换算 `{{frames}}` 用的帧率
const DEFAULT_FPS: i64 = 16;

/// 工作流里的占位值，如 `{{prompt}}`
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{(prompt|image|width|height|duration|frames|seed)\}\}").unwrap());

/// 与 Go 的 `url.QueryEscape` 一致：保留字母、数字与 `-_.~`，空格写作 `+`
const QUERY_VALUE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

impl Channel {
    pub(crate) async fn comfy_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let invalid = || Error::msg("ComfyUI 工作流不是 API 格式的 JSON，请在 ComfyUI 中用 Export (API) 重新导出");

        // 与 Go 的 `Decoder.Decode` 一致：只读第一个 JSON 值，其后的内容忽略
        let mut workflow = match serde_json::Deserializer::from_str(&self.workflow).into_iter::<Value>().next() {
            Some(Ok(Value::Object(workflow))) if !workflow.is_empty() => workflow,
            _ => return Err(invalid()),
        };

        let (width, height) = comfy_size(request);
        let mut values = Map::new();

        values.insert("prompt".into(), json!(request.image.prompt));
        values.insert("duration".into(), json!(request.duration));
        values.insert("seed".into(), json!(rand::random_range(0..(1i64 << 50))));
        values.insert("width".into(), json!(width));
        values.insert("height".into(), json!(height));
        values.insert("frames".into(), json!(i64::from(request.duration) * comfy_fps(&workflow) + 1));

        let needs_image = self.workflow.contains("{{image}}");
        let references = &request.image.references;

        if needs_image && references.is_empty() {
            return Err(Error::msg("这个 ComfyUI 工作流需要首帧"));
        }

        if !needs_image && !references.is_empty() {
            return Err(Error::msg("这个 ComfyUI 工作流没有接收首帧的 {{image}}"));
        }

        if needs_image {
            values.insert("image".into(), Value::String(self.comfy_upload(&references[0]).await?));
        }

        let mut client_id = [0u8; 16];
        rand::fill(&mut client_id);

        for item in workflow.values_mut() {
            fill_comfy(item, &values);
        }

        let payload = json!({"prompt": workflow, "client_id": hex::encode(client_id)});

        let body = match self.json_post("/prompt", &payload).await {
            Ok(body) => body,
            Err(error) => return Err(comfy_node_errors(error)),
        };

        let id = decode_task_id(&body, "prompt_id")?;
        let task = new_task(&id, "/history/%s")?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }

    /// 经 `POST /upload/image` 把首帧上传到 ComfyUI 的 input 目录，返回 LoadImage 节点要填的文件名（有子目录时带上子目录）
    async fn comfy_upload(&self, data: &[u8]) -> Result<String> {
        let (content_type, mut extension) = media_type(data);

        if extension.is_empty() {
            extension = ".png";
        }

        let random: [u8; 8] = rand::random();
        let part = multipart::Part::bytes(data.to_vec())
            .file_name(format!("shotpoet-{}{extension}", hex::encode(random)))
            .mime_str(&content_type)
            .map_err(|error| Error::msg(error.to_string()))?;

        let form = multipart::Form::new().part("image", part);
        let response = self.send(client().post(self.endpoint("/upload/image")).multipart(form), MAX_MODELS_RESPONSE).await?;

        #[derive(Deserialize)]
        struct Uploaded {
            #[serde(default)]
            name: String,
            #[serde(default)]
            subfolder: String,
        }

        let uploaded: Uploaded = serde_json::from_slice(&response)?;

        if uploaded.name.is_empty() {
            return Err(Error::msg("ComfyUI 没有返回上传后的文件名"));
        }

        if uploaded.subfolder.is_empty() {
            return Ok(uploaded.name);
        }

        Ok(format!("{}/{}", uploaded.subfolder, uploaded.name))
    }

    /// 轮询任务的历史记录直到任务结束，成功时返回输出的第一个 MP4 的 `/view` 路径；历史中没有时查队列，
    /// 任务出队与写入历史在 ComfyUI 中同时完成，不在队列时再读一次历史，仍没有说明任务已丢失（如 ComfyUI 重启过）
    pub(crate) async fn comfy_await(&self, task: &Task) -> Result<(Vec<u8>, String)> {
        loop {
            let (mut body, mut entry) = self.comfy_history(task).await?;

            if entry.is_none() && !self.comfy_queued(&task.id).await? {
                (body, entry) = self.comfy_history(task).await?;

                if entry.is_none() {
                    return Err(Error::msg("ComfyUI 的队列与历史中都没有这个任务，服务可能重启过"));
                }
            }

            if let Some(entry) = entry {
                if entry.status.status_str != "success" {
                    return Err(self.task_error("", &comfy_failure(&entry)));
                }

                return Ok((body, comfy_output(&entry)?));
            }

            wait_poll().await;
        }
    }

    /// 读取任务的历史记录，任务没有结束时为 `None`
    async fn comfy_history(&self, task: &Task) -> Result<(Vec<u8>, Option<History>)> {
        let body = self.json_get(&task.path).await?;
        let mut history: std::collections::HashMap<String, Option<History>> = serde_json::from_slice(&body)?;
        let entry = history.remove(&task.id).flatten();

        Ok((body, entry))
    }

    /// 判断任务是否还在 `GET /queue` 的执行中或等待中，各项的第二个元素是任务标识
    async fn comfy_queued(&self, id: &str) -> Result<bool> {
        let body = self.json_get("/queue").await?;
        let queue: std::collections::HashMap<String, Vec<Vec<Value>>> = serde_json::from_slice(&body)?;

        Ok(queue.values().flatten().any(|item| item.get(1).and_then(Value::as_str) == Some(id)))
    }
}

/// 按比例与分辨率算出宽高：短边取分辨率，长边按比例，都取 16 的倍数；比例为 `auto` 时按首帧的比例，没有首帧时按 16:9
fn comfy_size(request: &VideoRequest) -> (i64, i64) {
    let resolution = request.image.resolution.as_str();

    let short = match resolution {
        "2K" => 1440,
        "4K" => 2160,
        _ => match resolution.strip_suffix('p').unwrap_or(resolution).parse::<i64>() {
            Ok(value) if value > 0 => value,
            _ => 720,
        },
    };

    let mut ratio = ratio_value(&request.image.ratio);

    if ratio <= 0.0
        && let Some(first) = request.image.references.first()
        && let Some((width, height)) = image_size(first)
        && height > 0
    {
        ratio = f64::from(width) / f64::from(height);
    }

    if ratio <= 0.0 {
        ratio = 16.0 / 9.0;
    }

    let round = |value: f64| ((value / 16.0).round() as i64 * 16).max(16);
    let long = round(short as f64 * ratio.max(1.0 / ratio));

    if ratio >= 1.0 { (long, round(short as f64)) } else { (round(short as f64), long) }
}

/// 读取 PNG、JPEG 与 WebP 首帧的尺寸
fn image_size(data: &[u8]) -> Option<(u32, u32)> {
    let format = ::image::guess_format(data).ok()?;

    if !matches!(format, ::image::ImageFormat::Png | ::image::ImageFormat::Jpeg | ::image::ImageFormat::WebP) {
        return None;
    }

    ::image::ImageReader::with_format(Cursor::new(data), format).into_dimensions().ok()
}

/// 取工作流里输出节点的帧率（`fps` 或 `frame_rate` 输入，按节点标识的顺序取第一个数字），没有时为 `DEFAULT_FPS`
fn comfy_fps(workflow: &Map<String, Value>) -> i64 {
    for node in workflow.values() {
        let Some(inputs) = node.get("inputs") else { continue };

        for name in ["fps", "frame_rate"] {
            if let Some(Value::Number(number)) = inputs.get(name)
                && let Some(value) = number.as_f64()
                && value >= 1.0
            {
                return value.round() as i64;
            }
        }
    }

    DEFAULT_FPS
}

/// 把工作流里的占位值换成参数：整个值是占位值时换成对应类型的值（数字仍为数字），夹在文字中时按文字替换
fn fill_comfy(value: &mut Value, values: &Map<String, Value>) {
    match value {
        Value::Object(map) => map.values_mut().for_each(|item| fill_comfy(item, values)),
        Value::Array(items) => items.iter_mut().for_each(|item| fill_comfy(item, values)),
        Value::String(text) => {
            if let Some(found) = PLACEHOLDER.captures(text)
                && found[0] == **text
            {
                *value = values.get(&found[1]).cloned().unwrap_or(Value::Null);
                return;
            }

            let replaced = PLACEHOLDER.replace_all(text, |found: &regex::Captures| match values.get(&found[1]) {
                Some(item) => go_sprint(item),
                None => "<nil>".to_owned(),
            });

            *text = replaced.into_owned();
        }
        _ => {}
    }
}

/// 在工作流校验失败的原因后补上各节点的错误，如 `LoadImage: Invalid image file`
fn comfy_node_errors(error: Error) -> Error {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        node_errors: std::collections::BTreeMap<String, Node>,
    }

    #[derive(Deserialize)]
    struct Node {
        #[serde(default)]
        class_type: String,
        #[serde(default)]
        errors: Vec<NodeError>,
    }

    #[derive(Deserialize)]
    struct NodeError {
        #[serde(default)]
        message: String,
        #[serde(default)]
        details: String,
    }

    let Error::Api(mut failure) = error else { return error };

    let Ok(payload) = serde_json::from_slice::<Payload>(&failure.body) else { return Error::Api(failure) };

    let mut reasons = vec![failure.reason.clone()];

    for node in payload.node_errors.values() {
        for item in &node.errors {
            reasons.push(format!("{}: {} {}", node.class_type, item.message, item.details).trim().to_owned());
        }
    }

    failure.reason = reasons.into_iter().filter(|reason| !reason.is_empty()).collect::<Vec<_>>().join("; ");

    Error::Api(failure)
}

/// `GET /history/<任务>` 中的一项：任务结束后才出现，`status_str` 为 `success` 或 `error`，`messages` 中有 `execution_error` 等事件
#[derive(Deserialize)]
struct History {
    #[serde(default)]
    status: HistoryStatus,
    #[serde(default)]
    outputs: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Value>>,
}

#[derive(Default, Deserialize)]
struct HistoryStatus {
    #[serde(default)]
    status_str: String,
    #[serde(default)]
    messages: Vec<Vec<Value>>,
}

/// 从历史记录的事件中读出失败原因：执行出错时为节点类型与异常信息，被中断时说明中断
fn comfy_failure(entry: &History) -> String {
    for message in &entry.status.messages {
        if message.len() < 2 {
            continue;
        }

        match message[0].as_str().unwrap_or_default() {
            "execution_error" => {
                let node_type = message[1].get("node_type").and_then(Value::as_str).unwrap_or_default();
                let exception = message[1].get("exception_message").and_then(Value::as_str).unwrap_or_default();

                return format!("{node_type}: {}", exception.trim()).trim().to_owned();
            }
            "execution_interrupted" => return "任务在 ComfyUI 中被中断".to_owned(),
            _ => {}
        }
    }

    String::new()
}

/// 在各输出节点的 `images`、`gifs` 与 `videos` 中按节点标识的顺序找第一个 MP4，返回带文件名、子目录与类型的 `/view` 路径
fn comfy_output(entry: &History) -> Result<String> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        filename: String,
        #[serde(default)]
        subfolder: String,
        #[serde(default, rename = "type")]
        kind: String,
    }

    let escape = |value: &str| utf8_percent_encode(value, QUERY_VALUE).to_string().replace("%20", "+");

    for outputs in entry.outputs.values() {
        for field in ["images", "gifs", "videos"] {
            let Some(files) = outputs.get(field).and_then(|value| serde_json::from_value::<Vec<File>>(value.clone()).ok()) else {
                continue;
            };

            for file in files {
                if file.filename.to_lowercase().ends_with(".mp4") {
                    return Ok(format!(
                        "/view?filename={}&subfolder={}&type={}",
                        escape(&file.filename),
                        escape(&file.subfolder),
                        escape(&file.kind)
                    ));
                }
            }
        }
    }

    Err(Error::msg("ComfyUI 工作流没有输出 MP4 视频"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::{
        ApiError, ImageRequest,
        testing::{Reply, fast_waits, serve},
    };

    fn video(resolution: &str, ratio: &str) -> VideoRequest {
        VideoRequest {
            image: ImageRequest { prompt: "a cat".into(), resolution: resolution.into(), ratio: ratio.into(), ..Default::default() },
            duration: 5,
            ..Default::default()
        }
    }

    fn channel(base: &str, workflow: &str) -> Channel {
        Channel { provider: "comfyui".into(), kind: "video".into(), base_url: base.into(), workflow: workflow.into(), ..Default::default() }
    }

    #[test]
    fn sizes_follow_ratio_and_resolution() {
        assert_eq!(comfy_size(&video("720p", "16:9")), (1280, 720));
        assert_eq!(comfy_size(&video("720p", "9:16")), (720, 1280));
        assert_eq!(comfy_size(&video("480p", "1:1")), (480, 480));
        assert_eq!(comfy_size(&video("2K", "16:9")), (2560, 1440));
        assert_eq!(comfy_size(&video("4K", "9:16")), (2160, 3840));
        assert_eq!(comfy_size(&video("", "auto")), (1280, 720));
        assert_eq!(comfy_size(&video("720P", "4:3")), (960, 720));
        assert_eq!(comfy_size(&video("0p", "16:9")), (1280, 720));
    }

    #[test]
    fn auto_ratio_follows_the_first_frame() {
        let mut png = Vec::new();
        ::image::DynamicImage::new_rgb8(30, 60).write_to(&mut Cursor::new(&mut png), ::image::ImageFormat::Png).unwrap();

        let mut request = video("720p", "auto");
        request.image.references = vec![png];

        assert_eq!(comfy_size(&request), (720, 1440));
    }

    #[test]
    fn fps_comes_from_the_first_node_with_a_rate() {
        let workflow = |text: &str| serde_json::from_str::<Map<String, Value>>(text).unwrap();

        assert_eq!(comfy_fps(&workflow(r#"{"1":{"inputs":{"fps":24}},"2":{"inputs":{"fps":30}}}"#)), 24);
        assert_eq!(comfy_fps(&workflow(r#"{"1":{"inputs":{"fps":"x"}},"10":{"inputs":{"frame_rate":25.6}}}"#)), 26);
        assert_eq!(comfy_fps(&workflow(r#"{"1":{"inputs":{"fps":0.5}}}"#)), 16);
        assert_eq!(comfy_fps(&workflow(r#"{"1":{}}"#)), 16);
    }

    #[test]
    fn placeholders_keep_types() {
        let values = json!({"prompt": "a cat", "duration": 5, "seed": 7, "width": 1280, "height": 720, "frames": 81, "image": "x.png"});
        let values = values.as_object().unwrap();
        let mut workflow = json!({
            "1": {"inputs": {"text": "{{prompt}}", "frames": "{{frames}}", "label": "s={{seed}} {{prompt}}", "list": ["{{width}}", "{{image}}"], "keep": 3, "other": "{{unknown}}"}}
        });

        fill_comfy(&mut workflow, values);

        assert_eq!(
            workflow,
            json!({"1": {"inputs": {"text": "a cat", "frames": 81, "label": "s=7 a cat", "list": [1280, "x.png"], "keep": 3, "other": "{{unknown}}"}}})
        );
    }

    #[test]
    fn picks_the_first_mp4_in_node_order() {
        let entry: History = serde_json::from_value(json!({
            "status": {"status_str": "success"},
            "outputs": {
                "9": {"gifs": [{"filename": "z.mp4", "subfolder": "", "type": "output"}]},
                "10": {"images": [{"filename": "a.png"}]},
                "3": {"images": [{"filename": "a b.png"}], "videos": [{"filename": "My Clip.MP4", "subfolder": "v/1", "type": "output"}]}
            }
        }))
        .unwrap();

        // 节点标识按字符串排序：`10` 在 `3` 与 `9` 之前，但没有 MP4
        assert_eq!(comfy_output(&entry).unwrap(), "/view?filename=My+Clip.MP4&subfolder=v%2F1&type=output");

        let none: History = serde_json::from_value(json!({"outputs": {"1": {"images": [{"filename": "a.png"}]}}})).unwrap();
        assert_eq!(comfy_output(&none).unwrap_err().to_string(), "ComfyUI 工作流没有输出 MP4 视频");
    }

    #[test]
    fn failure_reasons() {
        let entry: History = serde_json::from_value(json!({"status": {"status_str": "error", "messages": [
            ["execution_start", {}],
            ["execution_error", {"node_type": "KSampler", "exception_message": " out of memory \n"}]
        ]}}))
        .unwrap();
        assert_eq!(comfy_failure(&entry), "KSampler: out of memory");

        let entry: History = serde_json::from_value(json!({"status": {"messages": [["execution_interrupted", {}]]}})).unwrap();
        assert_eq!(comfy_failure(&entry), "任务在 ComfyUI 中被中断");
        assert_eq!(comfy_failure(&serde_json::from_value(json!({})).unwrap()), "");
    }

    #[test]
    fn node_errors_extend_the_reason() {
        let body = br#"{"error":{"message":"Prompt outputs failed validation"},"node_errors":{"4":{"class_type":"LoadImage","errors":[{"message":"Invalid image file","details":"x.png"}]}}}"#;
        let error = Error::Api(ApiError {
            status_code: 400,
            reason: "Prompt outputs failed validation".into(),
            body: body.to_vec(),
            ..Default::default()
        });

        assert_eq!(comfy_node_errors(error).api().unwrap().reason, "Prompt outputs failed validation; LoadImage: Invalid image file x.png");
        assert_eq!(comfy_node_errors(Error::msg("x")).to_string(), "x");
    }

    #[tokio::test]
    async fn runs_a_workflow() {
        fast_waits();

        let mock = serve(|request| match (request.method.as_str(), request.path.split('?').next().unwrap()) {
            ("POST", "/upload/image") => Reply::json(200, json!({"name": "up.png", "subfolder": "sp"})),
            ("POST", "/prompt") => Reply::json(200, json!({"prompt_id": "p1"})),
            ("GET", "/history/p1") => Reply::json(200, json!({"p1": {"status": {"status_str": "success", "messages": []}, "outputs": {"7": {"videos": [{"filename": "o.mp4", "subfolder": "", "type": "output"}]}}}})),
            ("GET", "/view") => Reply::bytes(200, "MP4DATA"),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let workflow = r#"{"1":{"class_type":"LoadImage","inputs":{"image":"{{image}}"}},"2":{"class_type":"Save","inputs":{"fps":20,"text":"{{prompt}}","frames":"{{frames}}","seed":"{{seed}}"}}}"#;
        let mut request = video("720p", "16:9");
        let mut png = Vec::new();
        ::image::DynamicImage::new_rgb8(4, 4).write_to(&mut Cursor::new(&mut png), ::image::ImageFormat::Png).unwrap();
        request.image.references = vec![png];

        let result = channel(&mock.base, workflow).comfy_video(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"MP4DATA");

        let requests = mock.requests();
        assert_eq!(requests[0].path, "/upload/image");
        assert!(requests[0].headers["content-type"].starts_with("multipart/form-data"));
        assert!(requests[0].text().contains(r#"name="image"; filename="shotpoet-"#));

        let prompt = requests[1].json();
        assert_eq!(requests[1].path, "/prompt");
        assert_eq!(prompt["client_id"].as_str().unwrap().len(), 32);
        assert_eq!(prompt["prompt"]["1"]["inputs"]["image"], "sp/up.png");
        assert_eq!(prompt["prompt"]["2"]["inputs"]["text"], "a cat");
        assert_eq!(prompt["prompt"]["2"]["inputs"]["frames"], 101);
        assert!(prompt["prompt"]["2"]["inputs"]["seed"].is_u64());

        assert_eq!(requests[2].path, "/history/p1");
        assert_eq!(requests[3].path, "/view?filename=o.mp4&subfolder=&type=output");
    }

    #[tokio::test]
    async fn validates_the_workflow_and_reference() {
        let video_with = |references: usize| {
            let mut request = video("720p", "16:9");
            request.image.references = vec![vec![1]; references];
            request
        };
        let run = |workflow: &'static str, references: usize| async move {
            channel("http://127.0.0.1:1", workflow).comfy_video(&Ctx::default(), &video_with(references)).await.unwrap_err().to_string()
        };

        let invalid = "ComfyUI 工作流不是 API 格式的 JSON，请在 ComfyUI 中用 Export (API) 重新导出";
        assert_eq!(run("", 0).await, invalid);
        assert_eq!(run("{}", 0).await, invalid);
        assert_eq!(run("[1]", 0).await, invalid);
        assert_eq!(run(r#"{"1":{"inputs":{"image":"{{image}}"}}}"#, 0).await, "这个 ComfyUI 工作流需要首帧");
        assert_eq!(run(r#"{"1":{"inputs":{}}}"#, 1).await, "这个 ComfyUI 工作流没有接收首帧的 {{image}}");
    }

    #[tokio::test]
    async fn reports_failures_and_lost_tasks() {
        fast_waits();

        let mock = serve(|request| match request.path.as_str() {
            "/history/p1" => Reply::json(200, json!({"p1": {"status": {"status_str": "error", "messages": [["execution_error", {"node_type": "KSampler", "exception_message": "boom"}]]}}})),
            "/history/p2" => Reply::json(200, json!({})),
            "/queue" => Reply::json(200, json!({"queue_running": [], "queue_pending": [[1, "other", {}]]})),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let channel = channel(&mock.base, "{}");
        let task = |id: &str| Task { id: id.into(), path: format!("/history/{id}"), ..Default::default() };

        let error = channel.comfy_await(&task("p1")).await.unwrap_err();
        assert_eq!(error.api().unwrap().reason, "KSampler: boom");

        let error = channel.comfy_await(&task("p2")).await.unwrap_err();
        assert_eq!(error.to_string(), "ComfyUI 的队列与历史中都没有这个任务，服务可能重启过");
    }
}
