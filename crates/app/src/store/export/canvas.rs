//! 画布成片发布到资源库，优先把文件保存在用户选中的工作目录

use super::{Done, ExportPhase, ExportRecord, ExportRequest, Failure, Path, Pipeline, Shared, downloads, mark, set};
use shotpoet_core::api::library::UploadFile;
use std::io::ErrorKind;
use tokio::fs;

pub(super) async fn publish(
    context: &Pipeline,
    request: &ExportRequest,
    shared: &Shared,
    output: &Path,
    video: Option<Vec<u8>>,
) -> Result<Done, Failure> {
    // 经普通上传入库的成片由站点读取文件里的标识，其余由站点按时间线标识
    if context.local_canvas {
        mark::apply(context, request, shared, output).await?;
    }
    set(shared, ExportPhase::Uploading);
    let local_name = shotpoet_local::workspace::export_name(&request.project, 1);
    let published = if let Some(video) = video {
        context.client.upload_canvas_export(&request.edit, video, &request.timeline).await
    } else {
        let mut file = UploadFile::path(output).with_mime("video/mp4");
        file.name = local_name.clone();
        context.client.upload(&file).await
    };
    // 本机成片的归档不依赖云端发布成功
    let (id, name, created_at, upload, error) = match published {
        Ok(media) => {
            let id = media.output.id;
            let name = if media.title.trim().is_empty() { local_name } else { media.title };
            (id.clone(), name, media.created_at, Some(id), None)
        }
        Err(e) => (format!("desktop-{}", super::client_key()), local_name, Default::default(), None, Some(e.to_string())),
    };
    let marked = if context.local_canvas { Ok(()) } else { mark::apply(context, request, shared, output).await };
    set(shared, ExportPhase::Saving);
    let manual = if let Err(error) = marked {
        // 已经入库的成片不受本机这份的影响
        if upload.is_none() {
            return Err(error);
        }
        None
    } else if let Some((workspace, library)) = &context.destination {
        workspace.queue_export(library, output, &id, &request.project, &name).await.err().map(|_| output.to_owned())
    } else {
        save_download(output, &name).await.err().map(|_| output.to_owned())
    };
    let record = ExportRecord {
        edit: Some(request.edit.clone()),
        name: name.clone(),
        upload,
        error,
        title: Some(name),
        created_at,
        status: "done".into(),
        resolution: Some(request.resolution.clone()),
        fps: Some(request.fps.into()),
        ..Default::default()
    };
    Ok(Done { record, manual })
}

async fn save_download(output: &Path, name: &str) -> std::io::Result<()> {
    let directory = downloads().ok_or(ErrorKind::NotFound)?;
    fs::create_dir_all(&directory).await?;
    let mut source = fs::File::open(output).await?;
    for sequence in 1..1000 {
        let path = directory.join(shotpoet_local::workspace::export_name(name, sequence));
        let mut file = match fs::File::create_new(&path).await {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let saved = async {
            tokio::io::copy(&mut source, &mut file).await?;
            file.sync_all().await
        }
        .await;
        if saved.is_err() {
            drop(file);
            let _ = fs::remove_file(path).await;
        }
        return saved;
    }
    Err(ErrorKind::AlreadyExists.into())
}
