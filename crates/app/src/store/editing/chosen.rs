//! 各集、合集与各画布上次打开的方案，按站点、账号、工作区与项目记在用户数据目录的 `cuts.json`

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;

/// 项目（画布）对应的各范围与方案标识
type Chosen = BTreeMap<String, BTreeMap<String, String>>;

fn file() -> PathBuf {
    shotpoet_core::paths::data_dir().join("cuts.json")
}

/// 文件不存在或无法识别时从空记录开始
fn read(path: &Path) -> Chosen {
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

impl AppStore {
    fn chosen_key(&self) -> Option<String> {
        let project = self.project.as_deref()?;

        Some(format!("{:x}", Sha256::digest(format!("{}\n{project}", self.storage_scope()))))
    }

    /// 打开项目或画布时读出上次打开的方案，方案已不存在时由 `current_edit_ref` 回到第一套
    pub(in crate::store) fn restore_chosen_cuts(&mut self) {
        if let Some(chosen) = self.chosen_key().and_then(|key| read(&file()).remove(&key)) {
            self.editing.chosen = chosen.into_iter().collect();
        }
    }

    /// 切换到方案并记下，还没保存过的默认方案没有固定标识，只在本次打开期间有效
    pub(super) fn set_chosen_cut(&mut self, scope: String, id: String) {
        self.editing.chosen.insert(scope.clone(), id.clone());

        if id.starts_with("default:") {
            return;
        }

        let Some(key) = self.chosen_key() else { return };
        let path = file();
        let mut chosen = read(&path);

        if chosen.entry(key).or_default().insert(scope, id.clone()).as_ref() == Some(&id) {
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(&chosen) {
            let _ = std::fs::write(path, bytes);
        }
    }
}
