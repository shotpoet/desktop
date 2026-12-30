//! 本机剪辑工具偏好与外部编辑器入口

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use gpui_kit::{App, Global, SharedString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::process::Command;

use crate::i18n::{t, t_with};

mod concat;
mod jianying;
mod mcp;
mod project;

use mcp::Mcp;
pub(crate) use project::Project;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tool {
    #[default]
    ShotPoet,
    Jianying,
    Concat,
}

impl Tool {
    pub const ALL: [Self; 3] = [Self::ShotPoet, Self::Jianying, Self::Concat];

    pub fn label(self) -> String {
        match self {
            Self::ShotPoet => t("editors.builtin"),
            Self::Jianying => t("editors.jianying"),
            Self::Concat => "Concat".into(),
        }
    }

    pub fn available(self) -> bool {
        self != Self::Jianying || cfg!(any(target_os = "macos", all(windows, target_arch = "x86_64")))
    }

    pub fn options() -> Vec<(Self, SharedString)> {
        Self::ALL.into_iter().filter(|tool| tool.available()).map(|tool| (tool, tool.label().into())).collect()
    }

    /// 含工具名称的文案。中文名称与前文之间不留空格
    pub fn text(self, key: &str, vars: &[(&str, String)]) -> String {
        t_with(key, &[&[("tool", self.label())], vars].concat()).replace(" 剪映", "剪映")
    }

    pub fn action(self) -> String {
        self.text("editors.open", &[])
    }
}

#[derive(Clone, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub tool: Tool,
    pub concat: Option<PathBuf>,
}

impl Global for Settings {}

impl Settings {
    fn file() -> PathBuf {
        shotpoet_core::paths::data_dir().join("editing-tool.json")
    }

    pub fn load() -> Self {
        let mut settings: Self = fs::read(Self::file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        if !settings.tool.available() {
            settings.tool = Tool::ShotPoet;
        }
        settings
    }

    pub fn apply(self, cx: &mut App) -> bool {
        if self == *cx.global::<Settings>() {
            return true;
        }
        if self.save(cx).is_err() {
            crate::ui::toast::error(cx, t("account.saveFailed"));
            return false;
        }
        true
    }

    fn save(self, cx: &mut App) -> Result<()> {
        let path = Self::file();
        fs::create_dir_all(shotpoet_core::paths::data_dir())?;
        let temp = path.with_extension(format!("{}.tmp", shotpoet_editor::new_key()));
        if let Err(error) = fs::write(&temp, serde_json::to_vec(&self)?).and_then(|_| fs::rename(&temp, path)) {
            let _ = fs::remove_file(temp);
            return Err(error.into());
        }
        cx.set_global(self);
        cx.refresh_windows();
        Ok(())
    }

    pub fn concat_program(&self) -> Option<PathBuf> {
        if let Some(path) = self.concat.as_deref() {
            return concat_binary(path);
        }
        let mut candidates = Vec::new();
        #[cfg(target_os = "macos")]
        {
            candidates.push(PathBuf::from("/Applications/Concat.app"));
            if let Some(dirs) = directories::UserDirs::new() {
                candidates.push(dirs.home_dir().join("Applications/Concat.app"));
            }
        }
        #[cfg(windows)]
        {
            if let Some(dir) = env::var_os("LOCALAPPDATA") {
                candidates.push(PathBuf::from(dir).join("Programs/Concat/concat.exe"));
            }
            if let Some(dir) = env::var_os("ProgramFiles") {
                candidates.push(PathBuf::from(dir).join("Concat/concat.exe"));
            }
        }
        candidates.extend(search_paths().map(|path| path.join(if cfg!(windows) { "concat.exe" } else { "concat" })));
        candidates.iter().find_map(|p| concat_binary(p))
    }

    async fn connect(&self) -> Result<Mcp> {
        match self.tool {
            Tool::ShotPoet => bail!(t("editors.builtin")),
            Tool::Jianying => Mcp::start(jianying::command()?, jianying::TOOLS).await,
            Tool::Concat => {
                let executable = self.concat_program().context(t("editors.noConcat"))?;
                let mut command = local_command(&executable);
                command.args(["--mcp", "headless"]).env_remove("CONCAT_API_ADDRESS").env_remove("CONCAT_API_TOKEN");
                Mcp::start(command, concat::TOOLS).await
            }
        }
    }

    pub async fn check(&self) -> Result<String> {
        let mut client = self.connect().await?;
        let name = match self.tool {
            Tool::Concat => "concat_version",
            Tool::Jianying => "get_jianying_installation",
            Tool::ShotPoet => unreachable!(),
        };
        let result = client.call(name, json!({})).await;
        client.close().await;
        let value = result?;
        Ok(match self.tool {
            Tool::Concat => {
                let version = value["concat"].as_str().context(t("editors.protocol"))?;
                t_with("editors.ready", &[("tool", format!("Concat {version}"))])
            }
            Tool::Jianying => {
                ensure!(value["installationStatus"] == "installed", "{}", t("editors.noJianying"));
                self.tool.text("editors.ready", &[])
            }
            Tool::ShotPoet => unreachable!(),
        })
    }

    pub async fn send(&self, project: &Project, progress: &Progress) -> Result<Outcome> {
        let mut client = self.connect().await?;
        let result = match self.tool {
            Tool::Concat => concat::create(&mut client, project, progress).await.map(Outcome::Concat),
            Tool::Jianying => jianying::submit(&mut client, project, progress).await.map(Outcome::Jianying),
            Tool::ShotPoet => unreachable!(),
        };
        client.close().await;
        result
    }

    pub async fn open_concat(&self, project: &Path) -> Result<()> {
        let program = self.concat_program().context(t("editors.noConcat"))?;
        let mut child = local_command(&program)
            .arg("--project")
            .arg(project)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Ok(status) = tokio::time::timeout(Duration::from_millis(600), child.wait()).await {
            ensure!(status?.success(), "{}", t("editors.openFailed"));
        }
        Ok(())
    }
}

pub(crate) type Progress = tokio::sync::watch::Sender<String>;

pub(crate) enum Outcome {
    Concat(PathBuf),
    Jianying(String),
}

pub(crate) fn concat_binary(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    #[cfg(target_os = "macos")]
    if path.extension().is_some_and(|ext| ext == "app") {
        return concat_binary(&path.join("Contents/MacOS/concat"));
    }
    #[cfg(windows)]
    if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return None;
    }
    let metadata = path.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    metadata.is_file().then(|| path.to_owned())
}

fn search_paths() -> impl Iterator<Item = PathBuf> {
    let mut paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|p| p.is_absolute()).collect();
    #[cfg(unix)]
    paths.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    #[cfg(windows)]
    if let Some(root) = env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(root).join("nodejs"));
    }
    paths.into_iter()
}

fn local_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("SHOTPOET_") {
            command.env_remove(key);
        }
    }
    command
}
