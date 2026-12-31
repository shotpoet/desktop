//! 画布成片发布到资源库，优先把文件保存在用户选中的工作目录

use super::{Done, ExportPhase, ExportRecord, ExportRequest, Failure, Film, Path, Pipeline, Shared, api_failure, downloads, retained, set};
use crate::i18n::{t, t_with};
use shotpoet_core::api::library::UploadFile;
use std::io::ErrorKind;
use tokio::fs;

pub(super) async fn publish(context: &Pipeline, request: &ExportRequest, shared: &Shared, film: &mut Film) -> Result<Done, Failure> {
    set(shared, ExportPhase::Uploading);
    let local_name = shotpoet_local::workspace::export_name(&request.project, 1);
    let published = if context.local_canvas {
        let mut file = UploadFile::path(&film.path).with_mime("video/mp4");
        file.name = local_name.clone();
        context.client.upload(&file).await
    } else {
        let Ok(video) = std::fs::read(&film.path) else {
            film.keep = true;
            return Err(retained("agent.editing.exportWriteFailed", &film.path));
        };
        context.client.upload_canvas_export(&request.edit, video, &request.timeline).await
    };
    let media = match published {
        Ok(media) => media,
        Err(error) => {
            // 本机成片的归档不依赖云端发布成功
            set(shared, ExportPhase::Saving);
            if !archive(context, request, film, &format!("desktop-{}", super::client_key()), &local_name, true).await {
                return Err(retained("agent.editing.exportWriteFailed", &film.path));
            }
            let saved = t_with("agent.editing.exportUploadFailed", &[("name", local_name)]);

            return Err(match api_failure(&error) {
                Failure::Message(reason) if reason != t("agent.editing.exportFailed") => Failure::Message(format!("{reason}\n{saved}")),
                _ => Failure::Message(saved),
            });
        }
    };
    let id = media.output.id;
    let name = if media.title.trim().is_empty() { local_name } else { media.title };

    set(shared, ExportPhase::Saving);
    let manual = (!archive(context, request, film, &id, &name, false).await).then(|| film.path.clone());
    let record = ExportRecord {
        edit: Some(request.edit.clone()),
        name: name.clone(),
        upload: Some(id),
        title: Some(name),
        created_at: media.created_at,
        status: "done".into(),
        resolution: Some(request.resolution.clone()),
        fps: Some(request.fps.into()),
        ..Default::default()
    };
    Ok(Done { record, manual })
}

/// 成片存到磁盘资源库或下载目录，已存过时不再存；没有存成时文件留在原处。`again` 为之后还要重新上传，另留一份
async fn archive(context: &Pipeline, request: &ExportRequest, film: &mut Film, asset: &str, name: &str, again: bool) -> bool {
    if film.saved {
        return true;
    }

    let Some((workspace, library)) = &context.destination else {
        film.saved = save_download(&film.path, name).await.is_ok();
        film.keep = !film.saved;
        return film.saved;
    };

    let spare = again.then(|| super::cache_dir().join("exports").join(format!("{}.mp4", super::client_key())));

    if let Some(spare) = &spare {
        let _ = fs::create_dir_all(spare.with_file_name("")).await;
        if fs::hard_link(&film.path, spare).await.is_err() {
            let _ = fs::copy(&film.path, spare).await;
        }
    }

    // 登记后由磁盘资源库归档并清理这份文件
    film.keep = true;
    film.saved = workspace.queue_export(library, &film.path, asset, &request.project, name).await.is_ok();

    if let Some(spare) = spare {
        if film.saved {
            (film.path, film.keep) = (spare, false);
        } else {
            let _ = fs::remove_file(spare).await;
        }
    }

    film.saved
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
