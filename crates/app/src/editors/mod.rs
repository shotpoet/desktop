//! 本机剪辑工具偏好与剪映入口

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use gpui_kit::{App, Global, SharedString};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::i18n::{t, t_with};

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
}

impl Tool {
    pub const ALL: [Self; 2] = [Self::ShotPoet, Self::Jianying];

    pub fn label(self) -> String {
        match self {
            Self::ShotPoet => t("editors.builtin"),
            Self::Jianying => t("editors.jianying"),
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

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub tool: Tool,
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
}

pub(crate) type Progress = tokio::sync::watch::Sender<String>;

/// 把工程交给剪映，返回任务结束时的说明
pub(crate) async fn send(project: &Project, progress: &Progress) -> Result<String> {
    let mut client = Mcp::start(jianying::command()?, jianying::TOOLS).await?;
    let result = jianying::submit(&mut client, project, progress).await;

    client.close().await;

    result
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
