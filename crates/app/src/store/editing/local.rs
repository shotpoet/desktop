//! 无剪辑接口的画布按站点、账号、工作区和画布在本机保存剪辑方案

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;

#[derive(Clone)]
pub(super) struct LocalFile(PathBuf);

impl AppStore {
    pub(super) fn cut_file(&self) -> Option<PathBuf> {
        let board = self.canvas_board.as_deref()?;
        let team = self.account.workspace.as_ref().map(|team| team.key.as_str()).unwrap_or_default();
        let scope = format!("{}\n{}\n{}\n{}", self.client.site(), self.account.email, team, board);
        Some(shotpoet_core::paths::data_dir().join("canvas-edits").join(format!("{:x}.json", Sha256::digest(scope))))
    }

    pub(crate) fn use_local_cuts(&mut self) {
        self.editing.cuts.file = self.cut_file().map(LocalFile);
    }

    pub(crate) fn local_cuts(&self) -> bool {
        self.editing.cuts.file.is_some()
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Server(error.to_string())
}

fn plan(edit: Edit) -> EditPlan {
    EditPlan { edit, transcription: None }
}

fn read_edits(path: &Path) -> Result<Vec<Edit>, Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_error(e)),
    };
    let mut edits: Vec<Edit> = serde_json::from_slice(&bytes)?;
    for edit in &mut edits {
        edit.timeline = std::mem::take(&mut edit.timeline).normalized();
    }
    Ok(edits)
}

fn conflict() -> Error {
    Error::Status { status: 409, message: t("agent.editing.saveConflict") }
}

pub(super) fn as_api(error: SaveEditError) -> Error {
    match error {
        SaveEditError::Conflict { .. } => conflict(),
        SaveEditError::Api(e) => e,
    }
}

/// 同一画布的多个窗口在锁内重读文件，变更成功后原子替换
pub(super) fn write_locked<D: serde::Serialize, T, E: From<Error>>(
    path: &Path,
    read: impl FnOnce(&Path) -> Result<D, Error>,
    op: impl FnOnce(&mut D) -> Result<T, E>,
) -> Result<T, E> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let lock = File::options().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock")).map_err(io_error)?;
    lock.lock().map_err(io_error)?;
    let mut value = read(path)?;
    let result = op(&mut value)?;
    let bytes = serde_json::to_vec(&value).map_err(Error::from)?;
    let temp = path.with_extension(format!("{}.tmp", new_key()));
    let mut file = File::create_new(&temp).map_err(io_error)?;
    let written = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(temp);
    }
    written.map_err(io_error)?;
    Ok(result)
}

impl LocalFile {
    pub(super) async fn list(self) -> Result<Vec<EditPlan>, Error> {
        tokio::task::spawn_blocking(move || Ok(read_edits(&self.0)?.into_iter().map(plan).collect()))
            .await
            .map_err(|e| Error::Server(e.to_string()))?
    }

    async fn change<T: Send + 'static>(
        self,
        op: impl FnOnce(&mut Vec<Edit>) -> Result<T, SaveEditError> + Send + 'static,
    ) -> Result<T, SaveEditError> {
        tokio::task::spawn_blocking(move || {
            let path = self.0;
            write_locked(&path, read_edits, op)
        })
        .await
        .map_err(|e| Error::Server(e.to_string()))?
    }

    pub(super) async fn save(self, mut edit: Edit) -> Result<EditPlan, SaveEditError> {
        self.change(move |edits| {
            let previous = edit.revision;
            edit.revision = Some(previous.unwrap_or_default().saturating_add(1));
            if let Some(item) = edits.iter_mut().find(|item| item.key == edit.key) {
                if item.revision != previous {
                    return Err(SaveEditError::Conflict { message: t("agent.editing.saveConflict"), edit: Box::new(plan(item.clone())) });
                }
                *item = edit.clone();
            } else if previous.is_some() {
                return Err(conflict().into());
            } else {
                edits.push(edit.clone());
            }
            Ok(plan(edit))
        })
        .await
    }

    pub(super) async fn delete(self, key: String, revision: Option<i64>) -> Result<(), Error> {
        self.change(move |edits| {
            if edits.iter().any(|item| item.key == key && item.revision != revision) {
                return Err(conflict().into());
            }
            edits.retain(|item| item.key != key);
            Ok(())
        })
        .await
        .map_err(as_api)
    }
}
