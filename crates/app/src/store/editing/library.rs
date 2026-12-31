//! 剪辑台从资源库加入素材：列出生成与上传的图片、视频，选中的文件登记到工作台后放进时间线

use gpui_kit::ScrollHandle;
use serde_json::Value;
use shotpoet_core::agent::Upload;

use super::*;
use crate::canvas::cut::outputs_of;
use crate::store::assets::thumb;

/// 每次多列出的数量
const PAGE: usize = 40;

#[derive(Default)]
pub struct MediaLibrary {
    pub items: Vec<Upload>,
    pub loading: bool,
    pub failed: bool,
    /// 已列出的数量
    pub count: usize,
    pub scroll: ScrollHandle,
}

/// 可以放进主轨的图片与视频，新的在前
fn usable(generations: &Value, uploads: &Value) -> Vec<Upload> {
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut items: Vec<(String, Upload)> = Vec::new();

    for record in rows(generations) {
        // 生成的视频没有封面时还没处理完
        let files = outputs_of(&record, record["outputs"].as_array().map_or(&[], Vec::as_slice));

        items.extend(
            files
                .filter(|file| file.output.kind != "video" || file.output.image.is_some())
                .map(|file| (record["createdAt"].as_str().unwrap_or_default().to_owned(), file)),
        );
    }
    for record in rows(uploads) {
        items.extend(
            outputs_of(&record, std::slice::from_ref(&record["output"]))
                .map(|file| (record["createdAt"].as_str().unwrap_or_default().to_owned(), file)),
        );
    }

    items.retain(|(_, file)| matches!(file.output.kind.as_str(), "image" | "video"));
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items.into_iter().map(|(_, file)| file).collect()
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
        library.scroll = ScrollHandle::new();
        self.list_media(PAGE, cx);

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
                        this.list_media(this.editing.library.count.max(PAGE), cx);
                    }
                    Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                    _ => this.editing.library.failed = true,
                }

                cx.notify();
            });
        })
        .detach();
    }

    /// 列出前 `count` 项并读取预览图
    fn list_media(&mut self, count: usize, cx: &mut Context<Self>) {
        let library = &mut self.editing.library;

        library.count = count.min(library.items.len());

        let previews: Vec<_> = library.items[..library.count].iter().filter_map(library_preview).collect();

        for preview in previews {
            self.load_image(&preview, cx);
        }

        cx.notify();
    }

    /// 滚动到接近底部时再列出一页
    pub fn next_media_page(&mut self, cx: &mut Context<Self>) {
        let library = &self.editing.library;

        if library.count < library.items.len() && library.scroll.max_offset().y + library.scroll.offset().y < px(240.) {
            self.list_media(library.count + PAGE, cx);
        }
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

        if let Some(found) = self.editing.library.items.iter().find(|file| file.output.id == id).cloned() {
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
