//! 自带渠道的凭证只存本机：API Key 与 ComfyUI 工作流存系统钥匙串，渠道的供应商、地址与失效标记存用户数据目录的 `credentials.json`，
//! 云端只保存渠道的元数据

use std::{
    collections::BTreeMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::Mutex,
};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::vault;

/// 渠道标识与云端 `account_channels` 的记录标识一致：1 至 64 位字母、数字、下划线与连字符
fn valid_channel(channel: &str) -> bool {
    (1..=64).contains(&channel.len()) && channel.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid channel id")]
    InvalidChannel,
    #[error("provider is required")]
    ProviderRequired,
    #[error("API key is required")]
    ApiKeyRequired,
    #[error("workflow is required")]
    WorkflowRequired,
    #[error("secure storage error: {0}")]
    Vault(#[from] keyring::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid credentials file: {0}")]
    Format(#[from] serde_json::Error),
}

/// 渠道的元数据；`rejected` 表示凭证已失效（上游拒绝过这个 API Key，或执行时渠道地址与保存时不一致），重新保存 API Key 后去掉
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub provider: String,
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rejected: bool,
    #[serde(default, rename = "hasWorkflow", skip_serializing_if = "std::ops::Not::not")]
    pub has_workflow: bool,
}

/// 要保存的凭证：`api_key` 与 `workflow` 为 `None` 时沿用已保存的；ComfyUI 的 API Key 可以为空，工作流必须有
#[derive(Default)]
pub struct Params {
    pub api_key: Option<String>,
    pub workflow: Option<String>,
    pub provider: String,
    pub base_url: String,
}

/// 解密后的凭证与保存时的渠道地址，只在进程内交给执行器使用
#[derive(Clone, Debug)]
pub struct Saved {
    pub api_key: String,
    pub workflow: Option<String>,
    pub provider: String,
    pub base_url: String,
}

/// 渠道凭证的存储
pub struct Store {
    file: PathBuf,
    /// 钥匙串条目的命名空间，区分正式与测试使用
    namespace: String,
    lock: Mutex<()>,
}

impl Store {
    /// 使用用户数据目录
    pub fn open() -> Self {
        let dirs = ProjectDirs::from("ai", "shotpoet", "ShotPoet").expect("a home directory");

        Self::at(dirs.data_dir().join("credentials.json"), "channel")
    }

    pub fn at(file: PathBuf, namespace: &str) -> Self {
        Self { file, namespace: namespace.to_owned(), lock: Mutex::new(()) }
    }

    fn key(&self, channel: &str, field: &str) -> String {
        format!("{}:{channel}:{field}", self.namespace)
    }

    fn load(&self) -> Result<BTreeMap<String, Entry>, Error> {
        match fs::read(&self.file) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    /// 先写临时文件再改名，写入中途退出不会留下半个文件
    fn store(&self, entries: &BTreeMap<String, Entry>) -> Result<(), Error> {
        let directory = self.file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(directory)?;

        let temporary = self.file.with_extension("json.tmp");
        let mut file = fs::File::create(&temporary)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }

        file.write_all(&serde_json::to_vec_pretty(entries)?)?;
        file.sync_all()?;
        fs::rename(&temporary, &self.file)?;

        Ok(())
    }

    /// 列出已保存凭证的渠道，不含 API Key
    pub fn list(&self) -> Result<BTreeMap<String, Entry>, Error> {
        let _guard = self.lock.lock().unwrap();

        self.load()
    }

    /// 加密保存渠道的凭证，同一渠道再次保存时覆盖，没有给出的 API Key 与工作流沿用已保存的；给出了 API Key 时去掉凭证失效的标记
    pub fn save(&self, channel: &str, params: Params) -> Result<(), Error> {
        let provider = params.provider.trim().to_owned();
        let comfy = provider == "comfyui";

        if !valid_channel(channel) {
            return Err(Error::InvalidChannel);
        }
        if provider.is_empty() {
            return Err(Error::ProviderRequired);
        }

        let _guard = self.lock.lock().unwrap();
        let mut entries = self.load()?;
        let current = entries.get(channel).cloned();

        let api_key = match &params.api_key {
            Some(value) => value.trim().to_owned(),
            None => vault::get(&self.key(channel, "apiKey"))?.unwrap_or_default(),
        };
        let workflow = match &params.workflow {
            Some(value) => value.trim().to_owned(),
            None => vault::get(&self.key(channel, "workflow"))?.unwrap_or_default(),
        };

        if api_key.is_empty() && !comfy {
            return Err(Error::ApiKeyRequired);
        }
        if comfy && workflow.is_empty() {
            return Err(Error::WorkflowRequired);
        }

        if params.api_key.is_some() {
            vault::set(&self.key(channel, "apiKey"), &api_key)?;
        }
        if comfy && params.workflow.is_some() {
            vault::set(&self.key(channel, "workflow"), &workflow)?;
        }

        let rejected = params.api_key.is_none() && current.as_ref().is_some_and(|entry| entry.rejected);
        entries.insert(channel.to_owned(), Entry { provider, base_url: params.base_url.trim().to_owned(), rejected, has_workflow: comfy });

        self.store(&entries)
    }

    /// 把渠道的凭证标为失效：上游拒绝了 API Key 或渠道地址与保存时不一致，此后认领时不再上报这个渠道；
    /// 本机的 API Key 已换成别的（执行期间重新保存过）时不标
    pub fn reject(&self, channel: &str, api_key: &str) -> Result<(), Error> {
        let _guard = self.lock.lock().unwrap();
        let mut entries = self.load()?;

        let Some(entry) = entries.get_mut(channel) else { return Ok(()) };
        if vault::get(&self.key(channel, "apiKey"))?.as_deref() != Some(api_key) {
            return Ok(());
        }

        entry.rejected = true;

        self.store(&entries)
    }

    /// 删除渠道的凭证
    pub fn remove(&self, channel: &str) -> Result<(), Error> {
        let _guard = self.lock.lock().unwrap();
        let mut entries = self.load()?;

        if entries.remove(channel).is_none() {
            return Ok(());
        }

        vault::remove(&self.key(channel, "apiKey"))?;
        vault::remove(&self.key(channel, "workflow"))?;

        self.store(&entries)
    }

    /// 取出渠道的凭证、ComfyUI 的工作流与保存时的渠道地址；没有保存时返回 `None`
    pub fn read(&self, channel: &str) -> Result<Option<Saved>, Error> {
        let _guard = self.lock.lock().unwrap();

        let Some(entry) = self.load()?.remove(channel) else { return Ok(None) };

        Ok(Some(Saved {
            api_key: vault::get(&self.key(channel, "apiKey"))?.unwrap_or_default(),
            workflow: vault::get(&self.key(channel, "workflow"))?,
            provider: entry.provider,
            base_url: entry.base_url,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let directory = std::env::temp_dir().join(format!("shotpoet-credentials-{}", std::process::id()));
        let store = Store::at(directory.join("credentials.json"), "test-channel");

        store.save("c1", Params { api_key: Some(" sk-1 ".into()), provider: "atlascloud".into(), ..Default::default() }).unwrap();
        assert_eq!(store.read("c1").unwrap().unwrap().api_key, "sk-1");

        store.reject("c1", "sk-other").unwrap();
        assert!(!store.list().unwrap()["c1"].rejected);
        store.reject("c1", "sk-1").unwrap();
        assert!(store.list().unwrap()["c1"].rejected);

        // 只改地址时沿用 API Key 与失效标记，换 API Key 后去掉失效标记
        store.save("c1", Params { provider: "atlascloud".into(), base_url: "https://x".into(), ..Default::default() }).unwrap();
        assert!(store.list().unwrap()["c1"].rejected);
        store.save("c1", Params { api_key: Some("sk-2".into()), provider: "atlascloud".into(), ..Default::default() }).unwrap();
        assert!(!store.list().unwrap()["c1"].rejected);

        assert!(matches!(store.save("bad id", Params::default()), Err(Error::InvalidChannel)));

        store.remove("c1").unwrap();
        assert!(store.read("c1").unwrap().is_none());
        let _ = fs::remove_dir_all(directory);
    }
}
