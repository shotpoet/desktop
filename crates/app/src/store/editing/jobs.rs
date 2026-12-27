//! 以站点、账号、工作区和画板隔离剪辑任务。文件只记录云端标识、版本与写入状态

use super::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const LIMIT: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Speech {
    pub edit: String,
    pub key: String,
    pub revision: Option<i64>,
    pub written: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub(super) struct Clip {
    pub edit: String,
    pub item: String,
    pub from: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Erase {
    pub clip: Clip,
    pub key: String,
    pub precise: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Tasks {
    speech: Vec<Speech>,
    erasures: Vec<Erase>,
}

fn read(path: &Path) -> Result<Tasks, Error> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Tasks::default()),
        Err(err) => Err(Error::Server(err.to_string())),
    }
}

#[derive(Clone)]
pub(super) struct Jobs(PathBuf);

impl Jobs {
    pub(super) fn new(store: &AppStore) -> Option<Self> {
        store.cut_file().map(|path| Self(path.with_extension("tasks.json")))
    }

    async fn change(self, change: impl FnOnce(&mut Tasks) + Send + 'static) {
        let _ = tokio::task::spawn_blocking(move || {
            local::write_locked(&self.0, read, |tasks| {
                change(tasks);
                Ok::<_, Error>(())
            })
        })
        .await;
    }

    pub(super) async fn speech(self, edit: &str, key: &str) -> Option<Speech> {
        let tasks = tokio::task::spawn_blocking(move || read(&self.0)).await.ok()?.ok()?;
        tasks.speech.into_iter().find(|row| row.edit == edit && row.key == key)
    }

    pub(super) async fn save_speech(self, row: Speech) {
        self.change(move |tasks| {
            tasks.speech.retain(|old| old.key != row.key || old.edit != row.edit);
            tasks.speech.insert(0, row);
            tasks.speech.truncate(LIMIT);
        })
        .await;
    }

    pub(super) async fn forget_speech(self, edit: String, key: String) {
        self.change(move |tasks| tasks.speech.retain(|row| row.key != key || row.edit != edit)).await;
    }

    pub(super) async fn erasures(self) -> Vec<Erase> {
        let mut rows = tokio::task::spawn_blocking(move || read(&self.0)).await.ok().and_then(Result::ok).unwrap_or_default().erasures;
        rows.retain(|row| !row.key.is_empty() && row.key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        rows.truncate(LIMIT);
        rows
    }

    pub(super) async fn save_erasure(self, row: Erase) {
        self.change(move |tasks| {
            tasks.erasures.retain(|old| old.clip.edit != row.clip.edit || old.clip.item != row.clip.item);
            tasks.erasures.insert(0, row);
            tasks.erasures.truncate(LIMIT);
        })
        .await;
    }

    pub(super) async fn forget_erasure(self, key: String) {
        self.change(move |tasks| tasks.erasures.retain(|row| row.key != key)).await;
    }
}
