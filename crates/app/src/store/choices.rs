//! 图片与视频上次选用的模型与参数，按站点和账户保存在本机，新草稿与脚本展开据此填写

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::*;

const SHARED: [&str; 5] = ["model", "ratio", "resolution", "quality", "outputs"];

pub struct Choices(Value);

impl Default for Choices {
    fn default() -> Self {
        Self(read())
    }
}

fn file() -> std::path::PathBuf {
    shotpoet_core::paths::data_dir().join("canvas-models.json")
}

fn read() -> Value {
    std::fs::read(file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

impl AppStore {
    fn choices_key(&self) -> String {
        format!("{:x}", Sha256::digest(format!("{}\n{}", self.client.site(), self.account.email)))
    }

    /// 该类型上次的选择，没有选过时为空
    pub(crate) fn last_choice(&self, kind: &str) -> Value {
        self.acct.choices.0.get(self.choices_key()).and_then(|saved| saved.get(kind)).cloned().unwrap_or_default()
    }

    pub(crate) fn remember_choice(&mut self, draft: &Value) {
        let (kind, own): (_, &[&str]) = match draft["kind"].as_str() {
            Some("image") => ("image", &["transparent"]),
            Some("video") => ("video", &["duration", "sound"]),
            _ => return,
        };
        let fields = SHARED.iter().chain(own).filter(|field| !draft[**field].is_null());
        let choice = Value::Object(fields.map(|field| ((*field).to_owned(), draft[*field].clone())).collect::<Map<_, _>>());
        if self.last_choice(kind) == choice {
            return;
        }
        let mut saved = read();
        saved[self.choices_key()][kind] = choice;
        let path = file();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, saved.to_string());
        self.acct.choices.0 = saved;
    }
}
