//! 画布成片发布到资源库，优先把文件保存在用户选中的工作目录

use super::{
    Done, ExportPhase, ExportRecord, ExportRequest, Failure, Film, Path, PathBuf, Pipeline, Shared, api_failure, downloads, mark, retained,
    set,
};
use crate::i18n::{t, t_with};
use shotpoet_core::api::library::UploadFile;
use std::io::ErrorKind;
use tokio::fs;

pub(super) async fn publish(context: &Pipeline, request: &ExportRequest, shared: &Shared, film: &mut Film) -> Result<Done, Failure> {
    // 经普通上传入库的成片由站点读取文件里的标识，其余由站点按时间线标识
    if context.local_canvas {
        mark::apply(context, request, shared, film).await?;
    }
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
            let asset = format!("desktop-{}", super::client_key());
            if let Some(path) = archive(context, request, shared, film, &asset, &local_name, true).await? {
                return Err(retained("agent.editing.exportWriteFailed", &path));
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

    // 已经入库的成片不受本机这份的影响
    let manual = archive(context, request, shared, film, &id, &name, false).await.unwrap_or(None);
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

/// 成片存到磁盘资源库或下载目录，已存过时不再存；没有存成时返回文件所在的位置。`again` 为之后还要重新上传，另留一份
async fn archive(
    context: &Pipeline,
    request: &ExportRequest,
    shared: &Shared,
    film: &mut Film,
    asset: &str,
    name: &str,
    again: bool,
) -> Result<Option<PathBuf>, Failure> {
    if film.saved {
        return Ok(None);
    }

    // 带标识的副本存在本机，成片保持原样供上传
    let copy = mark::copy(context, request, shared, film).await?;
    let path = copy.clone().unwrap_or_else(|| film.path.clone());

    set(shared, ExportPhase::Saving);

    let Some((workspace, library)) = &context.destination else {
        film.saved = save_download(&path, name).await.is_ok();
        if copy.is_none() {
            film.keep = !film.saved;
        } else if film.saved {
            let _ = fs::remove_file(&path).await;
        }
        return Ok((!film.saved).then_some(path));
    };

    if copy.is_some() {
        film.saved = workspace.queue_export(library, &path, asset, &request.project, name).await.is_ok();
        return Ok((!film.saved).then_some(path));
    }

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

    Ok((!film.saved).then_some(path))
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
