//! 从资源库选图的弹层面板：上方为从设备上传，其下为资源库中生成完成的图片与上传的文件，新的在前，每行 4 张；
//! 面板本身不定位，由使用方放进 `ui::popup::popup`；已是参考图的图片描边并在右上角标出序号

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::library::MediaKind;

use super::widgets::cover;
use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::menu::{card, separator};

/// 先列出 40 张，滚动到接近底部时再列出 40 张
const PAGE: usize = 40;

/// 资源库中的一项
#[derive(Clone, Debug)]
pub struct LibraryItem {
    pub id: String,
    /// 原文件的站内路径
    pub url: String,
    /// 预览图的站内路径：图片为原图，视频为封面
    pub preview: Option<String>,
    pub name: String,
    pub created_at: String,
    pub video: bool,
    pub uploaded: bool,
}

/// 点选了一项
pub struct LibraryPicked(pub LibraryItem);

/// 点了「从设备上传」
pub struct LibraryUpload;

impl EventEmitter<LibraryPicked> for LibraryPicker {}
impl EventEmitter<LibraryUpload> for LibraryPicker {}

pub struct LibraryPicker {
    store: Entity<AppStore>,
    items: Option<Vec<LibraryItem>>,
    count: usize,
    scroll: ScrollHandle,
    videos: bool,
    videos_only: bool,
    upload: bool,
    full: bool,
    selected: Rc<dyn Fn(&str) -> usize>,
}

impl LibraryPicker {
    /// `videos` 同时列出视频，`videos_only` 只列视频，`upload` 显示「从设备上传」
    pub fn new(store: Entity<AppStore>, videos: bool, videos_only: bool, upload: bool, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let client = store.read(cx).client.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let uploads = client.uploads().await.unwrap_or_default();
                let generations = client.library_generations(200).await.unwrap_or_default();

                (uploads, generations)
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                let Ok((uploads, generations)) = result else { return };
                let mut items = Vec::new();

                for generation in generations {
                    let video = generation.kind == MediaKind::Video;
                    for output in generation.outputs {
                        let url =
                            if video { output.file.clone().or(output.video.clone()) } else { output.file.clone().or(output.image.clone()) };
                        let Some(url) = url else { continue };
                        if video && output.image.is_none() {
                            continue;
                        }
                        let name = if !output.title.is_empty() {
                            output.title.clone()
                        } else if !generation.title.is_empty() {
                            generation.title.clone()
                        } else {
                            output.id.clone()
                        };

                        items.push(LibraryItem {
                            id: output.id.clone(),
                            url,
                            preview: output.image.clone(),
                            name,
                            created_at: generation.created_at.clone(),
                            video,
                            uploaded: false,
                        });
                    }
                }

                for upload in uploads {
                    let output = upload.output;
                    let video = output.kind == MediaKind::Video;
                    let Some(url) = output.file.clone() else { continue };
                    if output.kind == MediaKind::Audio || output.status == "pending" {
                        continue;
                    }
                    let name = if upload.title.is_empty() { output.id.clone() } else { upload.title.clone() };

                    items.push(LibraryItem {
                        id: output.id.clone(),
                        url,
                        preview: if video { output.image.clone() } else { output.image.clone().or(output.file.clone()) },
                        name,
                        created_at: upload.created_at.clone(),
                        video,
                        uploaded: true,
                    });
                }

                items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                let paths: Vec<String> = items.iter().filter_map(|item| item.preview.clone()).take(120).collect();
                this.store.update(cx, |store, cx| store.prefetch_paths(paths, cx));
                this.items = Some(items);
                cx.notify();
            });
        })
        .detach();

        Self {
            store,
            items: None,
            count: PAGE,
            scroll: ScrollHandle::new(),
            videos,
            videos_only,
            upload,
            full: false,
            selected: Rc::new(|_| 0),
        }
    }

    /// 图片作为参考图的序号（从 1 开始），不是参考图时为 0
    pub fn set_selected(&mut self, selected: impl Fn(&str) -> usize + 'static) {
        self.selected = Rc::new(selected);
    }

    /// 参考图已达上限：不是参考图的图片淡化
    pub fn set_full(&mut self, full: bool, cx: &mut Context<Self>) {
        self.full = full;
        cx.notify();
    }
}

impl Render for LibraryPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let images = self.store.read(cx).images.clone();
        let shown: Vec<LibraryItem> = self
            .items
            .iter()
            .flatten()
            .filter(|item| if self.videos_only { item.video } else { self.videos || !item.video })
            .cloned()
            .collect();
        let loaded = self.items.is_some();
        let cell = (320. - 16. - 12.) / 4.;

        let grid = if shown.is_empty() {
            loaded.then(|| {
                div().px(px(8.)).pb(px(4.)).t_caption().text_color(p.tertiary).child(t("composer.library.empty")).into_any_element()
            })
        } else {
            Some(
                div()
                    .id("library-grid")
                    .track_scroll(&self.scroll)
                    .max_h(px(344.))
                    .h_flex()
                    .flex_wrap()
                    .items_start()
                    .content_start()
                    .gap(px(4.))
                    .overflow_y_scroll()
                    .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                        let remaining = this.scroll.max_offset().y + this.scroll.offset().y;
                        if remaining < px(240.) {
                            this.count += PAGE;
                            cx.notify();
                        }
                    }))
                    .children(shown.iter().take(self.count).map(|item| {
                        let number = (self.selected)(&item.id);
                        let picked = item.clone();
                        let dim = self.full && number == 0;

                        div()
                            .id(SharedString::from(format!("library-{}", item.id)))
                            .relative()
                            .size(px(cell))
                            .flex_none()
                            .overflow_hidden()
                            .rounded(px(8.))
                            .bg(p.surface_hover)
                            .cursor_pointer()
                            .when(dim, |tile| tile.opacity(0.4))
                            .child(cover(&images, item.preview.as_deref()))
                            .when(item.video, |tile| {
                                tile.child(div().absolute().top(px(4.)).left(px(4.)).child(icon("play", 12, p.on_image)))
                            })
                            .when(number > 0, |tile| {
                                tile.child(div().absolute().inset_0().rounded(px(8.)).border_2().border_color(p.accent)).child(
                                    div()
                                        .absolute()
                                        .top(px(4.))
                                        .right(px(4.))
                                        .size(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .bg(p.accent)
                                        .text_color(p.inverse)
                                        .t_tag()
                                        .child(number.to_string()),
                                )
                            })
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(LibraryPicked(picked.clone()))))
                    }))
                    .into_any_element(),
            )
        };

        card(p)
            .w(px(320.))
            .occlude()
            .when(self.upload, |panel| {
                panel
                    .child(
                        div()
                            .id("library-upload")
                            .h(px(36.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(12.))
                            .t_body()
                            .cursor_pointer()
                            .hover(|row| row.bg(p.surface_hover))
                            .child(
                                div().size(px(24.)).flex().items_center().justify_center().rounded(px(8.)).bg(p.surface_hover).child(icon(
                                    "upload",
                                    16,
                                    p.secondary,
                                )),
                            )
                            .child(t("composer.library.upload"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(LibraryUpload))),
                    )
                    .child(separator(p))
            })
            .child(
                div()
                    .px(px(8.))
                    .pb(px(8.))
                    .when(!self.upload, |label| label.pt(px(4.)))
                    .t_caption()
                    .text_color(p.tertiary)
                    .child(t("composer.mention.library")),
            )
            .children(grid)
    }
}
