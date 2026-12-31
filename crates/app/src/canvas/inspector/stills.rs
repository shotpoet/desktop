//! 视频结果担任参考图、首帧或尾帧时，生成请求里的封面帧换成从视频读出的原尺寸第一帧，随请求上传。读不出时仍用封面帧

use super::super::layout::media;
use super::super::media::Original;
use super::super::playback::Input;
use super::*;
use shotpoet_core::api::library::{UploadFile, UploadSource};

const TIMEOUT: Duration = Duration::from_secs(10);
/// 一次请求上传的文件合计不超过 95 MB
const LIMIT: usize = 90 << 20;

#[derive(Clone)]
pub(in crate::canvas) struct Still {
    poster: String,
    asset: String,
    input: Input,
}

impl Canvas {
    pub(super) fn stills(&self, inputs: &Value, cx: &App) -> Vec<Still> {
        let mut stills: Vec<Still> = vec![];
        for link in array(inputs).iter().filter(|link| matches!(string(&link["role"]), "ref" | "start" | "end")) {
            let Some((_, result)) = self.input_source(link).filter(|(source, _)| media(source) == "video") else { continue };
            let Some(poster) = result["image"].as_str().filter(|url| stills.iter().all(|still| still.poster != **url)) else { continue };
            let file = ["video", "file"].into_iter().find_map(|field| result[field].as_str().filter(|url| !url.is_empty()));
            if let Some(input) = file.and_then(|file| self.playback_input(file, cx)) {
                stills.push(Still { poster: poster.to_owned(), asset: string(&result["id"]).to_owned(), input });
            }
        }
        stills
    }
}

/// 返回换好参考文件的请求与随请求上传的文件，上传的文件以序号引用
pub(in crate::canvas) async fn attach(mut body: Value, stills: Vec<Still>) -> (Value, Vec<UploadFile>) {
    let frames = futures::future::join_all(stills.into_iter().map(|still| async move {
        let read = async {
            let source = still.input.resolve(still.asset).await;
            Original::frame_file(source, Some(0.), String::new()).await.ok()
        };
        tokio::time::timeout(TIMEOUT, read).await.ok().flatten().map(|file| (still.poster, file))
    }))
    .await;
    let frames: HashMap<_, _> = frames.into_iter().flatten().collect();
    let mut files: Vec<UploadFile> = vec![];
    let mut size = 0;
    let mut swap = |slot: &mut Value, name: String| {
        let frame = frames.get(string(&slot["url"]))?;
        let UploadSource::Bytes(data) = &frame.source else { return None };
        if size + data.len() > LIMIT {
            return None;
        }
        size += data.len();
        let mut file = UploadFile::bytes(name, data.clone());
        file.mime = frame.mime.clone();
        files.push(file);
        *slot = json!({"upload":files.len() - 1});
        Some(files.len() - 1)
    };
    let mut marked = HashMap::new();
    for (index, slot) in body["refs"].as_array_mut().into_iter().flatten().enumerate() {
        let url = string(&slot["url"]).to_owned();
        if let Some(upload) = swap(slot, format!("reference-{}", index + 1)) {
            marked.entry(url).or_insert(upload);
        }
    }
    if body["endFrame"].is_object() {
        swap(&mut body["endFrame"], "end-frame".to_owned());
    }
    // 落在参考图上的标注随参考图写成上传的序号
    for part in body["prompt"].as_array_mut().into_iter().flatten().filter(|part| part["region"].is_object()) {
        if let Some(upload) = marked.get(string(&part["image"])) {
            part["image"] = json!(format!("upload:{upload}"));
        }
    }
    (body, files)
}
