//! 画布成片发布到资源库，优先把文件保存在用户选中的工作目录

use super::{Done, ExportPhase, ExportRecord, ExportRequest, Failure, Path, Pipeline, Shared, api_failure, downloads, result_unknown, set};
use std::io::ErrorKind;
use tokio::fs;

pub(super) async fn publish(
    context: &Pipeline,
    request: &ExportRequest,
    shared: &Shared,
    output: &Path,
    video: Vec<u8>,
) -> Result<Done, Failure> {
    set(shared, ExportPhase::Saving);
    let write_error = |_| Failure::LibraryWrite(output.to_owned());
    let staged = match context.workspace.as_ref() {
        Some(workspace) if workspace.root().await.map_err(write_error)?.is_some() => {
            let token = workspace.stage_export(&request.project, &video).await.map_err(write_error)?;
            Some((workspace, token))
        }
        _ => None,
    };

    set(shared, ExportPhase::Uploading);
    let upload = match context.client.upload_canvas_export(&request.edit, video, &request.timeline).await {
        Ok(upload) => upload,
        Err(error) => {
            if let Some((workspace, token)) = staged {
                workspace.discard_export(&token, result_unknown(&error)).await;
            }
            return Err(match api_failure(&error) {
                Failure::Message(message) => Failure::Message(format!("{message}\n{}", output.display())),
                failure => failure,
            });
        }
    };

    set(shared, ExportPhase::Saving);
    let id = upload.output.id;
    let name = if upload.title.trim().is_empty() { format!("{}.mp4", request.project) } else { upload.title };
    let manual = if let Some((workspace, token)) = staged {
        match workspace.commit_export(&token, &id, &name).await {
            Ok(committed) => committed.manual.then_some(committed.file),
            Err(_) => Some(output.to_owned()),
        }
    } else {
        save_download(output, &name).await.err().map(|_| output.to_owned())
    };
    let record = ExportRecord {
        edit: Some(request.edit.clone()),
        name: name.clone(),
        upload: Some(id),
        title: Some(name),
        created_at: upload.created_at,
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
