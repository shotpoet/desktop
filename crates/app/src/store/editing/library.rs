//! 剪辑台从资源库加入素材：列出生成与上传的图片、视频，选中的文件登记到工作台后放进时间线

use std::collections::HashSet;

use serde_json::Value;
use shotpoet_core::agent::Upload;

use super::*;
use crate::canvas::cut::outputs_of;
use crate::store::assets::thumb;

/// 资源库里的一个文件
pub struct LibraryFile {
    pub file: Upload,
    /// 由用户上传，不是生成的结果
    pub uploaded: bool,
    pub favorite: bool,
}

#[derive(Default)]
pub struct MediaLibrary {
    pub items: Vec<LibraryFile>,
    pub loading: bool,
    pub failed: bool,
    /// 读完过一次
    pub loaded: bool,
}

/// 可以放进主轨的图片与视频，新的在前
fn usable(generations: &Value, uploads: &Value) -> Vec<LibraryFile> {
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut items: Vec<(String, LibraryFile)> = Vec::new();

    for record in rows(generations) {
        let outputs = record["outputs"].as_array().map_or(&[][..], Vec::as_slice);
        let favorites: HashSet<&str> = outputs.iter().filter(|o| o["favorite"] == true).filter_map(|o| o["id"].as_str()).collect();
        let created = record["createdAt"].as_str().unwrap_or_default();

        // 生成的视频没有封面时还没处理完
        items.extend(outputs_of(&record, outputs).filter(|file| file.output.kind != "video" || file.output.image.is_some()).map(|file| {
            let favorite = favorites.contains(file.output.id.as_str());

            (created.to_owned(), LibraryFile { file, uploaded: false, favorite })
        }));
    }
    for record in rows(uploads) {
        let favorite = record["favorite"] == true || record["output"]["favorite"] == true;
        let created = record["createdAt"].as_str().unwrap_or_default();

        items.extend(
            outputs_of(&record, std::slice::from_ref(&record["output"]))
                .map(|file| (created.to_owned(), LibraryFile { file, uploaded: true, favorite })),
        );
    }

    items.retain(|(_, item)| matches!(item.file.output.kind.as_str(), "image" | "video"));
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items.into_iter().map(|(_, item)| item).collect()
}

impl AppStore {
    /// 打开资源库时读取，已列出的内容保留到读完
    pub fn load_media_library(&mut self, cx: &mut Context<Self>) {
        let library = &mut self.editing.library;

        if library.loading {
            return;
        }

        library.loading = true;
        library.failed = false;
        cx.notify();

        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let (generations, uploads) = tokio::try_join!(client.get("/api/generations"), client.get("/api/uploads"))?;

                Ok::<_, Error>(usable(&generations, &uploads))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                this.editing.library.loading = false;

                match result {
                    Ok(Ok(items)) => {
                        this.editing.library.items = items;
                        this.editing.library.loaded = true;
                    }
                    Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                    _ => this.editing.library.failed = true,
                }

                cx.notify();
            });
        })
        .detach();
    }

    /// 记下读文件得到的时长，片段按它重新排列
    pub fn set_media_seconds(&mut self, measured: Vec<(String, f64)>, cx: &mut Context<Self>) {
        self.editing.seconds.extend(measured);
        self.rebuild_sources();
        cx.notify();
    }

    /// 工作台里没有时长的文件补上已读到的时长
    pub(in crate::store) fn fill_seconds(&mut self) {
        let Some(board) = self.board.as_mut() else { return };

        let made = board.generations.iter_mut().flat_map(|generation| &mut generation.outputs);

        for output in board.uploads.iter_mut().map(|upload| &mut upload.output).chain(made).filter(|output| output.duration <= 0.0) {
            if let Some(seconds) = self.editing.seconds.get(&output.id) {
                output.duration = *seconds;
            }
        }
    }

    /// 片段用到的文件不在工作台时，从资源库的列表登记，保存后由站点随工作台返回
    pub(super) fn register_source(&mut self, item: &Item) {
        let Some(id) = item.upload.as_deref() else { return };

        if self.board.as_ref().is_none_or(|board| board.file_output(id).is_some()) {
            return;
        }

        if let Some(found) = self.editing.library.items.iter().map(|item| &item.file).find(|file| file.output.id == id).cloned() {
            if let Some(board) = self.board.as_mut() {
                board.uploads.push(found);
            }
        } else if let Some(audio) = self.editing.audios.iter().find(|upload| upload.output.id == id).cloned() {
            self.add_uploads(std::slice::from_ref(&audio));
        }
    }
}

/// 列表里的预览图：没有封面的视频为空
pub fn library_preview(file: &Upload) -> Option<String> {
    let output = &file.output;
    let source = output.image.as_deref().or_else(|| output.file.as_deref().filter(|_| output.kind == "image"))?;

    Some(thumb(source, 320))
}
