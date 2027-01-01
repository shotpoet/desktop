//! 时间线上的书签，按站点、账号、工作区、项目与方案记在用户数据目录的 `bookmarks.json`

use std::collections::BTreeMap;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::*;

/// 相距这么近（秒）的两个书签算作同一个
const NEAR: f64 = 0.05;

fn file() -> PathBuf {
    shotpoet_core::paths::data_dir().join("bookmarks.json")
}

fn read() -> BTreeMap<String, Vec<f64>> {
    std::fs::read(file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

impl AppStore {
    fn bookmark_key(&self) -> Option<String> {
        let edit = self.current_edit_ref().map(edit_id)?;

        Some(format!("{:x}", Sha256::digest(format!("{}\n{}\n{edit}", self.storage_scope(), self.project.as_deref()?))))
    }

    /// 当前方案的书签，按时间先后
    pub fn bookmarks(&mut self) -> Vec<f64> {
        let Some(key) = self.bookmark_key() else { return Vec::new() };

        self.editing.bookmarks.entry(key).or_insert_with_key(|key| read().remove(key).unwrap_or_default()).clone()
    }

    /// 播放头处有没有书签
    pub fn bookmarked(&mut self) -> bool {
        let now = self.editing.playhead;

        self.bookmarks().iter().any(|time| (time - now).abs() < NEAR)
    }

    /// 在播放头处加上书签，已有时去掉
    pub fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let now = self.editing.playhead;
        let mut times = self.bookmarks();
        let before = times.len();

        times.retain(|time| (time - now).abs() >= NEAR);

        if times.len() == before {
            times.push(now);
            times.sort_by(f64::total_cmp);
        }

        self.save_bookmarks(times);
        cx.notify();
    }

    pub fn remove_bookmark(&mut self, time: f64, cx: &mut Context<Self>) {
        let mut times = self.bookmarks();

        times.retain(|entry| (entry - time).abs() >= NEAR);
        self.save_bookmarks(times);
        cx.notify();
    }

    fn save_bookmarks(&mut self, times: Vec<f64>) {
        let Some(key) = self.bookmark_key() else { return };
        let path = file();
        let mut saved = read();

        if times.is_empty() {
            saved.remove(&key);
        } else {
            saved.insert(key.clone(), times.clone());
        }

        self.editing.bookmarks.insert(key, times);

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(&saved) {
            let _ = std::fs::write(path, bytes);
        }
    }
}
