//! 第二步：角色与场景的设定图，以及整部片子的画面风格

use super::progress::{Picture, cast, elements};
use super::view::{link, press, square};
use super::*;
use crate::canvas::layout::{media, output_ready, preview};
use crate::ui::wash::Wash as _;
use crate::ui::{
    dialog::nested,
    motion::{cubic_out, element_tween},
    popup::BoundsCell,
    stub::{self, Cover, Stub, Tint},
};
use shotpoet_core::api::library::UploadFile;

const CARD: f32 = 228.;
const GAP: f32 = 16.;
const TITLE: f32 = 56.;
const PORTRAIT: f32 = 200.;

/// 正在编辑的角色或场景
pub(super) struct Card {
    pub(super) name: Bound,
    pub(super) prompt: Bound,
}

/// 没有设定图的数量
pub(super) struct Missing {
    total: usize,
    /// 有描述，可以直接生成
    pub(super) drawable: usize,
}

fn tint(group: &str) -> Tint {
    if group == PEOPLE { Tint::Character } else { Tint::Scene }
}

fn kind_label(group: &str) -> String {
    t(if group == PEOPLE { "desktop.assets.character" } else { "desktop.assets.scene" })
}

impl Canvas {
    pub(super) fn missing_assets(&self, script: &str, doc: &Value) -> Missing {
        let blank = |element: &&Value| matches!(self.element_picture(script, element), Picture::Missing | Picture::Failed(_));
        let missing: Vec<_> = elements(doc).filter(blank).collect();
        let drawable = missing.iter().filter(|element| !string(&element["prompt"]).trim().is_empty()).count();
        Missing { total: missing.len(), drawable }
    }

    pub(super) fn assets_lead(&self, missing: &Missing, p: Palette) -> AnyElement {
        let blank = missing.total - missing.drawable;
        let note = if blank > 0 {
            t_with("desktop.canvas.board.missing.blank", &[("count", blank.to_string())])
        } else if missing.total > 0 {
            t_with("desktop.canvas.board.missing.pictures", &[("count", missing.total.to_string())])
        } else {
            return div().into_any_element();
        };
        div()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .t_caption()
            .text_color(p.primary)
            .child(icon("info", 16, p.warning))
            .child(div().min_w_0().truncate().child(note))
            .into_any_element()
    }

    pub(super) fn assets_page(&self, sheet: &Sheet, doc: &Value, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let groups = [PEOPLE, SCENES].map(|group| self.asset_group(sheet, doc, group, p, window, cx));
        div()
            .id("story-assets")
            .size_full()
            .overflow_y_scroll()
            .px(px(16.))
            .v_flex()
            .gap(px(GAP))
            .children(groups)
            .child(self.style_group(sheet, doc, p, cx))
            .child(div().flex_none().h(px(1.)))
            .into_any_element()
    }

    fn asset_group(
        &self,
        sheet: &Sheet,
        doc: &Value,
        group: &'static str,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = array(&doc[group]);
        let empty = items.is_empty();
        let folded = empty || sheet.folded.contains(group);
        let amount =
            element_tween(window, cx, SharedString::from(format!("story-fold-{group}")), if folded { 0. } else { 1. }, 360, cubic_out);
        let lines = items.len().div_ceil(4);
        let inner = lines as f32 * (stub::height(CARD) + GAP);
        let room = items.len() < MAX_ELEMENTS;
        let cards: Vec<_> =
            if amount > 0.01 { items.iter().map(|element| self.asset_card(sheet, doc, group, element, cx)).collect() } else { vec![] };
        let title = format!("{}（{}）", kind_label(group), items.len());
        div()
            .flex_none()
            .w_full()
            .h(px(TITLE + inner * amount))
            .rounded(px(12.))
            .bg(p.background)
            .overflow_hidden()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(TITLE))
                    .px(px(16.))
                    .gap(px(8.))
                    .child(
                        div()
                            .id(group)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.))
                            .rounded(px(8.))
                            .when(!empty, |d| {
                                d.cursor_pointer().wash(p.surface_pressed).on_click(cx.listener(move |this, _, _, cx| {
                                    let Some(sheet) = &mut this.inspector.sheet else { return };
                                    if !sheet.folded.remove(group) {
                                        sheet.folded.insert(group);
                                    }
                                    cx.notify();
                                }))
                            })
                            .child(
                                icon("chevron-right", 16, p.primary).with_transformation(Transformation::rotate(percentage(0.25 * amount))),
                            ),
                    )
                    .child(div().flex_1().t_heading().font_weight(FontWeight::MEDIUM).text_color(p.primary).child(title))
                    .child(
                        link(SharedString::from(format!("story-add-{group}")), "plus", t("desktop.canvas.board.add"), 24., room, p).when(
                            room,
                            |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(part) = this.add_script_row(group, None, cx) {
                                        if let Some(sheet) = &mut this.inspector.sheet {
                                            sheet.folded.remove(group);
                                        }
                                        this.open_asset(group, &part, window, cx);
                                    }
                                }))
                            },
                        ),
                    ),
            )
            .child(div().px(px(16.)).h_flex().flex_wrap().gap(px(GAP)).children(cards))
            .into_any_element()
    }

    fn cover_of(&self, group: &str, picture: &Picture, cx: &App) -> Cover {
        let note = |glyph, key: &str| Cover::Note(glyph, t(&format!("desktop.canvas.board.picture.{key}")).into());
        match picture {
            Picture::Ready(_, path) => match self.store.read(cx).image(path) {
                Some(image) => Cover::Image(image),
                None => Cover::Glyph("type-image"),
            },
            Picture::Missing => note("plus", if group == PEOPLE { "character" } else { "scene" }),
            Picture::Draft(_) => note("image-sparkle", "draft"),
            Picture::Pending(_) => note("time", "pending"),
            Picture::Failed(_) => note("info", "failed"),
        }
    }

    fn asset_card(&self, sheet: &Sheet, doc: &Value, group: &'static str, element: &Value, cx: &Context<Self>) -> AnyElement {
        let part = id(element).to_owned();
        let picture = self.element_picture(&sheet.node, element);
        let shots = array(&doc[SHOTS]).iter().filter(|shot| cast(doc, shot).iter().any(|other| id(other) == part)).count();
        let target = Row { group, key: part.clone().into(), revision: sheet.revision };
        let at = BoundsCell::default();
        let bounds = at.clone();
        let (open, view) = (cx.weak_entity(), cx.weak_entity());
        Stub::new(format!("story-asset-{part}"), CARD, tint(group), kind_label(group), title_of(element))
            .time(t_with("desktop.canvas.board.appears", &[("count", shots.to_string())]))
            .cover(self.cover_of(group, &picture, cx))
            .menu(at, t("common.more"), None, move |window, cx| {
                let _ = open.update(cx, |this, cx| this.asset_menu(&target, bounds.get(), window, cx));
            })
            .on_open(move |window, cx| {
                let _ = view.update(cx, |this, cx| this.open_asset(group, &part, window, cx));
            })
            .into_any_element()
    }

    fn style_group(&self, sheet: &Sheet, doc: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let style = string(&doc["style"]).trim();
        let blank = style.is_empty();
        div()
            .flex_none()
            .w_full()
            .p(px(16.))
            .rounded(px(12.))
            .bg(p.background)
            .v_flex()
            .gap(px(12.))
            .child(div().t_heading().font_weight(FontWeight::MEDIUM).text_color(p.primary).child(t("desktop.canvas.board.style.title")))
            .child(
                div()
                    .id("story-style")
                    .relative()
                    .w_full()
                    .min_h(px(64.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(p.surface)
                    .t_body()
                    .text_color(if blank { p.tertiary } else { p.secondary })
                    .cursor_text()
                    .child(if blank { t("desktop.canvas.board.style.empty") } else { style.to_owned() })
                    .on_click(cx.listener(|this, _, window, cx| this.start_cell("", "", "style", window, cx)))
                    .children(self.cell_editor(sheet, "", "", "style", (962., 96.), p, cx)),
            )
    }

    pub(super) fn open_asset(&mut self, group: &'static str, part: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.bind_field((group, part, "name"), true, window, cx) else { return };
        let Some(prompt) = self.bind_field((group, part, "prompt"), false, window, cx) else { return };
        let Some(sheet) = &mut self.inspector.sheet else { return };
        sheet.cell = None;
        sheet.card = Some(Card { name, prompt });
        cx.notify();
    }

    fn asset_menu(&mut self, target: &Row, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if target.locate(self).is_none() {
            return;
        }
        let owner = self.owner();
        let item = |glyph, label: String, enabled, apply: fn(&mut Self, &Row, Bounds<Pixels>, &mut Window, &mut Context<Self>)| {
            let target = target.clone();
            self.row_action(glyph, label, enabled, cx, move |this, window, cx| {
                if target.locate(this).is_some() {
                    apply(this, &target, at, window, cx);
                }
            })
        };
        let entries = vec![
            item("pencil", t("desktop.canvas.board.card.edit"), true, |this, row, _, window, cx| {
                let row = row.clone();
                cx.defer_in(window, move |this, window, cx| this.open_asset(row.group, &row.key, window, cx));
                let _ = this;
            }),
            item("image-sparkle", t("desktop.canvas.board.card.draw"), owner, |this, row, _, window, cx| {
                this.draw_element(&row.key, window, cx)
            }),
            item("picture", t("desktop.canvas.board.card.pick"), true, |_, row, at, window, cx| {
                let row = row.clone();
                cx.defer_in(window, move |this, window, cx| this.pick_menu(&row, at, window, cx));
            }),
            item("upload", t("common.upload"), owner, |this, row, _, _, cx| this.upload_element(&row.key, cx)),
            menu::Entry::Separator,
            item("delete", t("common.delete"), true, |this, row, _, window, cx| this.remove_element(row, window, cx)),
        ];
        self.open_entries(entries, 184., at, None, window, cx);
    }

    fn remove_element(&mut self, target: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = target.locate(self) else { return };
        let group = target.group;
        self.edit_script(None, cx, |doc| remove(doc, group, row));
        if let Some(sheet) = &mut self.inspector.sheet {
            sheet.card = None;
        }
        self.focus.focus(window, cx);
    }

    fn draw_element(&mut self, part: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.inspector.sheet.as_ref().map(|sheet| sheet.node.clone()) else { return };
        self.open_batch(&node, batch::Kind::Assets, Some(part), window, cx);
    }

    /// 从画布上已有的图片里选一张作为设定图
    fn pick_menu(&mut self, target: &Row, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let pictures: Vec<_> = self
            .nodes
            .iter()
            .filter(|node| media(node) == "image" && output_ready(crate::canvas::layout::output(node)))
            .filter_map(|node| Some((key(node).to_owned(), crate::canvas::edit::title(node), preview(node)?.to_owned())))
            .collect();
        if pictures.is_empty() {
            return toast::error(cx, t("desktop.canvas.board.card.noPictures"));
        }
        store.update(cx, |store, cx| store.ensure_images(pictures.iter().map(|picture| picture.2.clone()).collect(), cx));
        let entries = pictures
            .into_iter()
            .map(|(node, name, path)| {
                let canvas = cx.weak_entity();
                let (target, store) = (target.clone(), store.clone());
                menu::Entry::Custom(std::rc::Rc::new(move |_, cx, close| {
                    let p = cx.theme();
                    let image = store.read(cx).image(&path);
                    let (canvas, target, node) = (canvas.clone(), target.clone(), node.clone());
                    menu::row(SharedString::from(format!("story-pick-{node}")), p, false)
                        .child(
                            div()
                                .flex_none()
                                .size(px(28.))
                                .rounded(px(6.))
                                .bg(p.background)
                                .children(image.map(|image| img(image).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover))),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .on_click(move |_, window, cx| {
                            let _ = canvas.update(cx, |this, cx| {
                                let Some(script) = this.inspector.sheet.as_ref().map(|sheet| sheet.node.clone()) else { return };
                                if target.locate(this).is_some() {
                                    this.inspector.progress.record(&script, &[(target.key.to_string(), node.clone())]);
                                    cx.notify();
                                }
                            });
                            close(window, cx);
                        })
                        .into_any_element()
                }))
            })
            .collect();
        self.open_entries(entries, 240., at, Some(Place::new(Side::Below, Align::Start, 4.).menu()), window, cx);
    }

    /// 上传的图片放在脚本节点右侧，并作为这个角色或场景的设定图
    fn upload_element(&mut self, part: &str, cx: &mut Context<Self>) {
        let Some(script) = self.inspector.sheet.as_ref().map(|sheet| sheet.node.clone()) else { return };
        let Some(rect) = self.boxes.get(&script).copied() else { return };
        let part = part.to_owned();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("common.upload").into()),
        });
        let epoch = self.access_epoch;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(path) = paths.into_iter().next().filter(|_| this.access_epoch == epoch) else { return };
                this.imports.keep_for(script, part);
                this.upload_files(vec![UploadFile::path(path)], (rect.x + rect.w + 160., rect.y), cx);
            });
        })
        .detach();
    }

    pub(super) fn card_view(&self, sheet: &Sheet, doc: &Value, p: Palette, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let card = sheet.card.as_ref().filter(|_| !sheet.closing)?;
        let (group, part) = (card.name.group, card.name.part.clone());
        let element = array(&doc[group]).iter().find(|element| id(element) == part)?;
        let picture = self.element_picture(&sheet.node, element);
        let target = Row { group, key: part.clone().into(), revision: sheet.revision };
        let image = picture.path().and_then(|path| self.store.read(cx).image(path));
        let owner = self.owner();
        let note = match &picture {
            Picture::Missing => Some(if group == PEOPLE { "character" } else { "scene" }),
            Picture::Draft(_) => Some("draft"),
            Picture::Pending(_) => Some("pending"),
            Picture::Failed(_) => Some("failed"),
            Picture::Ready(..) => None,
        };
        let portrait = div()
            .flex_none()
            .size(px(PORTRAIT))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(p.background)
            .v_flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .children(image.map(|image| img(image).w(px(PORTRAIT)).h(px(PORTRAIT)).rounded(px(12.)).object_fit(ObjectFit::Cover)))
            .children(note.map(|note| {
                div().px(px(12.)).text_center().t_caption().text_color(p.tertiary).child(t(&format!("desktop.canvas.board.picture.{note}")))
            }));
        let field = |label: String, state: &Entity<TextareaState>, height: f32, inset: f32| {
            div().v_flex().gap(px(6.)).child(div().t_caption_strong().text_color(p.secondary).child(label)).child(
                div()
                    .h(px(height))
                    .px(px(4.))
                    .py(px(inset))
                    .rounded(px(8.))
                    .bg(p.background)
                    .t_body()
                    .text_color(p.primary)
                    .child(Textarea::new(state).appearance(false).bordered(false).h(px(height - inset * 2.))),
            )
        };
        let at = BoundsCell::default();
        let bounds = at.clone();
        let (pick, delete) = (target.clone(), target);
        let (drawn, sent) = (part.clone(), part.clone());
        let sources = div()
            .h_flex()
            .gap(px(4.))
            .child(
                link("story-card-draw", "image-sparkle", t("desktop.canvas.board.card.draw"), 36., owner, p)
                    .when(owner, |d| d.on_click(cx.listener(move |this, _, window, cx| this.draw_element(&drawn, window, cx)))),
            )
            .child(
                link("story-card-pick", "picture", t("desktop.canvas.board.card.pick"), 36., true, p)
                    .relative()
                    .child(at.track())
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_menu(&pick, bounds.get(), window, cx))),
            )
            .child(
                link("story-card-upload", "upload", t("common.upload"), 36., owner, p)
                    .when(owner, |d| d.on_click(cx.listener(move |this, _, _, cx| this.upload_element(&sent, cx)))),
            );
        let close = cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| this.leave_layer(window, cx));
        let done = cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| this.leave_layer(window, cx));
        let panel = div()
            .id("story-card")
            .w(px(672.))
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(56.))
                    .pl(px(16.))
                    .pr(px(12.))
                    .child(div().flex_1().t_heading().child(kind_label(group)))
                    .child(square("story-card-close", "close", 32., t("common.close"), true, p).on_click(close)),
            )
            .child(
                div().h_flex().items_start().gap(px(16.)).px(px(16.)).child(portrait).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .v_flex()
                        .gap(px(12.))
                        .child(field(t("composer.script.columns.name"), &card.name.state, 36., 0.))
                        .child(field(t("composer.script.columns.prompt"), &card.prompt.state, 116., 2.)),
                ),
            )
            .child(div().px(px(12.)).pt(px(12.)).child(sources))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(64.))
                    .px(px(16.))
                    .child(
                        link("story-card-delete", "delete", t("common.delete"), 36., true, p)
                            .ml(px(-8.))
                            .on_click(cx.listener(move |this, _, window, cx| this.remove_element(&delete, window, cx))),
                    )
                    .child(div().flex_1())
                    .child(press("story-card-done", t("desktop.canvas.board.done"), true, true, p).on_click(done)),
            );
        let target = cx.weak_entity();
        Some(
            div()
                .id("story-card-modal")
                .child(nested(window, p, panel, move |window, cx| {
                    let _ = target.update(cx, |this, cx| this.leave_layer(window, cx));
                }))
                .into_any_element(),
        )
    }
}
