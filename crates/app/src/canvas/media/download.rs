//! 单个原件另存为文件，多选时保存到同一目录并保留同名文件

use super::*;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

struct Download {
    id: String,
    path: String,
    stem: String,
    ext: String,
}

impl Download {
    fn from_node(node: &Value) -> Option<Self> {
        if !ready(node) {
            return None;
        }
        let out = output(node);
        let path = out["file"].as_str().or(out["video"].as_str()).or_else(|| preview(node).filter(|_| media(node) == "image"))?;
        if !path.starts_with("/api/") {
            return None;
        }
        let ext = Path::new(path.split('?').next()?)
            .extension()
            .and_then(|v| v.to_str())
            .filter(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "png" | "jpeg" | "jpg" | "webp" | "mp4" | "mov" | "webm" | "mp3" | "wav" | "ogg" | "m4a"
                )
            })
            .unwrap_or(match media(node) {
                "video" => "mp4",
                "audio" => "mp3",
                _ => "png",
            });
        let stem = basename(node).replace(['<', '>', '"', '|', '?', '*'], " ").replace(char::is_control, " ");
        Some(Self { id: out["id"].as_str()?.to_owned(), path: path.to_owned(), stem, ext: ext.to_owned() })
    }

    async fn copy_to(&self, dir: &Path, local: Option<PathBuf>, client: &shotpoet_core::api::Client) -> Result<(), Error> {
        let mut index = 1;
        let (path, mut file) = loop {
            let suffix = if index == 1 { String::new() } else { format!(" ({index})") };
            let path = dir.join(format!("{}{suffix}.{}", self.stem, self.ext));
            match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await {
                Ok(file) => break (path, file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => index += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let result = async {
            if let Some(source) = local {
                tokio::io::copy(&mut tokio::fs::File::open(source).await?, &mut file).await?;
            } else {
                let mut response = client.media_response(&self.path).await?.error_for_status().map_err(reqwest::Error::without_url)?;
                while let Some(chunk) = response.chunk().await? {
                    file.write_all(&chunk).await?;
                }
            }
            file.flush().await?;
            Ok(())
        }
        .await;
        drop(file);
        if result.is_err() {
            let _ = tokio::fs::remove_file(&path).await;
        }
        result
    }
}

impl Canvas {
    pub(in crate::canvas) fn can_download_selection(&self) -> bool {
        self.can_download(&self.selected)
    }

    pub(in crate::canvas) fn can_download(&self, ids: &[String]) -> bool {
        self.owner() && ids.iter().filter_map(|k| self.node(k)).any(|node| Download::from_node(node).is_some())
    }

    pub(in crate::canvas) fn download_media(&mut self, cx: &mut Context<Self>) {
        self.download_nodes(&self.selected.clone(), cx);
    }

    pub(in crate::canvas) fn download_nodes(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        self.panel = None;
        let files: Vec<_> = ids.iter().filter_map(|k| self.node(k)).filter_map(Download::from_node).collect();
        let workspace = self.store.read(cx).local.as_ref().map(|local| local.workspace.clone());
        let client = self.client(cx);
        if files.is_empty() {
            return;
        }
        if files.len() == 1 {
            let file = files.into_iter().next().unwrap();
            cx.spawn(async move |this, cx| {
                let local =
                    shotpoet_core::spawn(async move { workspace?.locate(&file.id, None).await.ok().flatten() }).await.ok().flatten();
                let _ = this.update(cx, |this, cx| {
                    let name = format!("{}.{}", file.stem, file.ext);
                    let path = local.as_ref().map(|v| v.to_string_lossy().into_owned()).unwrap_or(file.path);
                    if this.owner() {
                        this.store.update(cx, |store, cx| store.download_file(path, name, local.is_some(), cx));
                    }
                });
            })
            .detach();
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("common.download").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let result = shotpoet_core::spawn(async move {
                let mut failed = false;
                for file in files {
                    let local = if let Some(ws) = &workspace { ws.locate(&file.id, None).await.ok().flatten() } else { None };
                    failed |= file.copy_to(&dir, local, &client).await.is_err();
                }
                (dir, failed)
            })
            .await;
            let _ = this.update(cx, |_, cx| match result {
                Ok((dir, false)) => cx.reveal_path(&dir),
                _ => toast::error(cx, t("agent.storyboard.saveFailed")),
            });
        })
        .detach();
    }
}
