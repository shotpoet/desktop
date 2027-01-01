//! 当前工作区的资产：生成记录、上传文件与合集，首页的创作历程与资产库共用

use std::sync::Arc;

use shotpoet_core::api::library::{Collection, CollectionSave, LibraryGeneration, Upload, UploadFile};

use super::storyboard::failure_text;
use super::*;

/// 一次读取的生成记录条数
const LIMIT: u32 = 600;

#[derive(Clone, Default)]
pub struct Library {
    pub generations: Arc<Vec<LibraryGeneration>>,
    pub uploads: Arc<Vec<Upload>>,
    pub collections: Arc<Vec<Collection>>,
    pub loaded: bool,
    pub loading: bool,
    pub failed: bool,
    /// 正在上传的文件数
    pub uploading: usize,
}

impl AppStore {
    pub fn pull_library(&mut self, cx: &mut Context<Self>) {
        if self.library.loading || self.client.workspace_gone() {
            return;
        }
        self.library.loading = true;
        self.library.failed = false;
        cx.notify();

        let source = self.client.clone();
        cx.spawn(async move |this, cx| {
            let client = source.clone();
            let result =
                shotpoet_core::spawn(
                    async move { tokio::try_join!(client.library_generations(LIMIT), client.uploads(), client.collections()) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.library.loading = false;
                if !Arc::ptr_eq(&source, &this.client) {
                    return;
                }
                match result {
                    Ok(Ok((mut generations, uploads, collections))) => {
                        generations.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                        this.library.generations = Arc::new(generations);
                        this.library.uploads = Arc::new(uploads);
                        this.library.collections = Arc::new(collections);
                        this.library.loaded = true;
                    }
                    Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                    _ => this.library.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 执行一次资产写入，成功后重新读取
    fn write_library<F>(&mut self, work: F, failure: &'static str, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), Error>> + Send + 'static,
    {
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(work).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                    Ok(Err(error)) => this.toast(failure_text(&error, &t(failure)), cx),
                    Err(_) => this.toast(t(failure), cx),
                }
                this.pull_library(cx);
            });
        })
        .detach();
    }

    /// 把资产加入或移出标签，标签不存在时新建
    pub fn tag_asset(&mut self, name: String, asset: Option<String>, remove: bool, cx: &mut Context<Self>) {
        let current = self.library.collections.iter().find(|item| item.name == name).map(|item| item.key.clone());
        let save = CollectionSave { name: current.is_none().then_some(name), names: asset.map(|id| vec![id]), remove };
        let client = self.client.clone();
        self.write_library(
            async move {
                match current {
                    Some(key) => client.update_collection(&key, &save).await.map(drop),
                    None => client.create_collection(&save).await.map(drop),
                }
            },
            "desktop.assets.saveFailed",
            cx,
        );
    }

    pub fn rename_tag(&mut self, key: String, name: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let save = CollectionSave { name: Some(name), ..Default::default() };
        self.write_library(async move { client.update_collection(&key, &save).await.map(drop) }, "desktop.assets.saveFailed", cx);
    }

    pub fn delete_tag(&mut self, key: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.write_library(async move { client.delete_collection(&key).await }, "desktop.assets.saveFailed", cx);
    }

    pub fn favorite_asset(&mut self, id: String, on: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.write_library(async move { client.set_favorite(&id, on).await }, "desktop.assets.saveFailed", cx);
    }

    pub fn delete_asset(&mut self, id: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.write_library(async move { client.delete_assets(&[id]).await }, "desktop.assets.deleteFailed", cx);
    }

    pub fn upload_assets(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        for path in paths.into_iter().filter(|path| path.is_file()) {
            self.library.uploading += 1;
            let client = self.client.clone();
            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move { client.upload(&UploadFile::path(path)).await }).await;
                let _ = this.update(cx, |this, cx| {
                    this.library.uploading = this.library.uploading.saturating_sub(1);
                    match result {
                        Ok(Ok(upload)) => Arc::make_mut(&mut this.library.uploads).insert(0, upload),
                        Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                        Ok(Err(error)) => this.toast(failure_text(&error, &t("desktop.assets.uploadFailed")), cx),
                        Err(_) => this.toast(t("desktop.assets.uploadFailed"), cx),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }
}
