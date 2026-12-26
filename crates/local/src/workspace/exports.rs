//! 已在站点登记的成片按资源库标识排队，文件和队列都保存在本机

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PendingExport {
    library: String,
    token: String,
    project: String,
    name: String,
}

impl Workspace {
    fn export_source(&self, token: &str) -> Result<PathBuf> {
        if token.len() != 32 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::Outside);
        }
        Ok(self.data_dir.join("exports").join(format!("{token}.mp4")))
    }

    /// 在开始渲染时确定目标库，挂载点离线时使用本机保存的标识
    pub async fn export_library(&self, root: &Path) -> Result<String> {
        self.read_settings(|s| s.library_id.clone().filter(|_| s.root.as_deref() == Some(root))).await?.ok_or(Error::NotSelected)
    }

    /// 原片保留在当前工作区，直至共享目录内的登记完成
    pub async fn queue_export(&self, library: &str, source: &Path, asset: &str, project: &str, name: &str) -> Result<()> {
        check_asset(asset)?;
        let token = source.file_stem().and_then(|s| s.to_str()).ok_or(Error::Outside)?;
        if self.export_source(token)? != source || !fs::symlink_metadata(source).await?.is_file() {
            return Err(Error::Outside);
        }
        self.change_settings(|settings| {
            let entry =
                PendingExport { library: library.to_owned(), token: token.to_owned(), project: project.to_owned(), name: name.to_owned() };
            settings.pending_exports.insert(asset.to_owned(), entry);
        })
        .await
    }

    pub(super) async fn queued_source(&self, asset: &str) -> Result<Option<PathBuf>> {
        let token = self
            .read_settings(|s| s.pending_exports.get(asset).filter(|e| Some(&e.library) == s.library_id.as_ref()).map(|e| e.token.clone()))
            .await?;
        let Some(token) = token else { return Ok(None) };
        let path = self.export_source(&token)?;
        Ok(fs::symlink_metadata(&path).await.is_ok_and(|m| m.is_file()).then_some(path))
    }

    pub(crate) async fn queued_exports(&self) -> Result<Vec<String>> {
        self.read_settings(|s| {
            s.pending_exports.iter().filter(|(_, e)| Some(&e.library) == s.library_id.as_ref()).map(|(id, _)| id.to_owned()).collect()
        })
        .await
    }

    pub(crate) async fn flush_export(&self, root: &Path, asset: &str) -> Result<()> {
        let entry = self.read_settings(|s| s.pending_exports.get(asset).cloned()).await?.ok_or(Error::NotStaged)?;
        if self.verify(root).await? != entry.library {
            return Err(Error::Unavailable);
        }
        let source = self.export_source(&entry.token)?;
        if !fs::symlink_metadata(&source).await?.is_file() {
            return Err(Error::Outside);
        }
        let folder = self.output_dir(root, &entry.project, "export").await?;
        // 重启前已登记的成片，核对原件后再清除本机队列
        let archived = match self.find(root, asset).await {
            Some(path)
                if path.parent() == Some(folder.as_path())
                    && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| !is_staged_name(n)) =>
            {
                crate::fsutil::same_contents(&path, &source).await?
            }
            _ => false,
        };
        if !archived {
            let token = random_hex(12);
            let temporary = folder.join(format!(".{token}.mp4"));
            let copy = async {
                let mut original = fs::File::open(&source).await?;
                let mut file = fs::File::create_new(&temporary).await?;
                let bytes = tokio::io::copy(&mut original, &mut file).await?;
                file.sync_all().await?;
                if bytes == 0 || bytes != original.metadata().await?.len() || self.verify(root).await? != entry.library {
                    return Err(Error::Unavailable);
                }
                Ok(())
            }
            .await;
            if let Err(error) = copy {
                let _ = fs::remove_file(&temporary).await;
                return Err(error);
            }
            self.staged.lock().unwrap().insert(token.clone(), temporary);
            let committed = self.commit_export(&token, asset, &entry.name).await?;
            if committed.manual {
                return Err(Error::Unavailable);
            }
        }
        self.change_settings(|settings| {
            if settings.pending_exports.get(asset).is_some_and(|e| e.token == entry.token) {
                settings.pending_exports.remove(asset);
            }
        })
        .await?;
        let _ = fs::remove_file(source).await;
        Ok(())
    }
}
