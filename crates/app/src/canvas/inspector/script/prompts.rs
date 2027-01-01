//! 第三步：逐镜核对参考图与最终提示词，以及单个镜头的提示词编辑

use super::progress::{cast, prompted};
use super::view::{link, press, square, tick};
use super::*;
use crate::ui::{dialog::nested, popup::BoundsCell};

const ROW: f32 = 70.;
const TITLE: f32 = 40.;
const THUMB: f32 = 42.;

/// 正在编辑提示词的镜头
pub(super) struct Writer {
    pub(super) image: Bound,
    pub(super) video: Bound,
    at: BoundsCell,
}

/// 镜头的编号，从 01 起
pub(super) fn shot_number(index: usize) -> String {
    t_with("desktop.canvas.board.shot", &[("number", format!("{:02}", index + 1))])
}

impl Canvas {
    /// 出场的角色与场景都有设定图
    fn furnished(&self, script: &str, doc: &Value, shot: &Value) -> bool {
        cast(doc, shot).iter().all(|element| self.element_picture(script, element).path().is_some())
    }

    /// 可以合成、但还没有提示词的镜头
    pub(super) fn ready_shots(&self, sheet: &Sheet, doc: &Value) -> Vec<String> {
        let shots = array(&doc[SHOTS]).iter();
        shots.filter(|shot| !prompted(shot) && self.furnished(&sheet.node, doc, shot)).map(|shot| id(shot).to_owned()).collect()
    }

    pub(super) fn compose_shots(&mut self, cx: &mut Context<Self>) {
        let (Some(sheet), Some(edit)) = (&self.inspector.sheet, &self.inspector.active) else { return };
        let mut parts = self.ready_shots(sheet, &edit.value["script"]);
        parts.retain(|part| sheet.chosen.as_ref().is_none_or(|chosen| chosen.contains(part)));
        self.edit_script(None, cx, |doc| {
            for shot in doc[SHOTS].as_array_mut().into_iter().flatten().filter(|shot| parts.iter().any(|part| id(shot) == part)) {
                compose::fill(shot, false);
            }
        });
    }

    fn choose_shots(&mut self, parts: &[String], on: bool, cx: &mut Context<Self>) {
        let (Some(sheet), Some(edit)) = (&self.inspector.sheet, &self.inspector.active) else { return };
        let doc = &edit.value["script"];
        let all =
            || array(&doc[SHOTS]).iter().filter(|shot| self.furnished(&sheet.node, doc, shot)).map(|shot| id(shot).to_owned()).collect();
        let mut chosen: HashSet<String> = sheet.chosen.clone().unwrap_or_else(all);
        for part in parts {
            if on {
                chosen.insert(part.clone());
            } else {
                chosen.remove(part);
            }
        }
        if let Some(sheet) = &mut self.inspector.sheet {
            sheet.chosen = Some(chosen);
        }
        cx.notify();
    }

    pub(super) fn prompts_page(&self, sheet: &Sheet, doc: &Value, room: f32, p: Palette, cx: &Context<Self>) -> AnyElement {
        let shots = array(&doc[SHOTS]);
        let open: Vec<_> = shots.iter().filter(|shot| self.furnished(&sheet.node, doc, shot)).map(|shot| id(shot).to_owned()).collect();
        let chosen =
            |part: &str| open.iter().any(|other| other == part) && sheet.chosen.as_ref().is_none_or(|chosen| chosen.contains(part));
        let count = open.iter().filter(|part| chosen(part)).count();
        let state = if count == 0 {
            Some(false)
        } else if count == shots.len() {
            Some(true)
        } else {
            None
        };
        let fits = TITLE + ROW * shots.len() as f32 + 2. <= room;
        let head = |label: &str| div().child(t(&format!("desktop.canvas.board.columns.{label}")));
        let any = !open.is_empty();
        let whole = open.clone();
        let header = div()
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(TITLE))
            .rounded_t(px(9.))
            .bg(p.background)
            .border_b_1()
            .border_color(p.surface_pressed)
            .t_caption_strong()
            .text_color(p.secondary)
            .child(div().w(px(48.)).pl(px(13.)).child(tick(state, any, 4., p).id("story-choose-all").when(any, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.choose_shots(&whole, state == Some(false), cx)))
            })))
            .child(head("shot").w(px(136.)))
            .child(head("refs").w(px(172.)))
            .child(head("prompt").flex_1())
            .child(head("status").w(px(171.)))
            .child(head("tools").w(px(47.)));
        let rows = shots.iter().enumerate().map(|(index, shot)| {
            let part = id(shot).to_owned();
            let elements = cast(doc, shot);
            let complete = self.furnished(&sheet.node, doc, shot);
            let on = chosen(&part);
            let written = named(doc, string(&shot["image"]));
            let size = string(&shot["size"]).trim();
            let length = format!("{}s", shots::seconds(shot));
            let meta = if size.is_empty() { length } else { format!("{size} · {length}") };
            let thumbs = elements.iter().enumerate().take(3).map(|(slot, element)| {
                let image = self.element_picture(&sheet.node, element).path().and_then(|path| self.store.read(cx).image(path));
                let missing = self.element_picture(&sheet.node, element).path().is_none();
                let group = if array(&doc[PEOPLE]).iter().any(|other| id(other) == id(element)) { PEOPLE } else { SCENES };
                let element_id = id(element).to_owned();
                div()
                    .id((SharedString::from(format!("story-ref-{part}")), slot))
                    .relative()
                    .flex_none()
                    .size(px(THUMB))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .map(|d| {
                        if missing {
                            d.border_1().border_dashed().border_color(p.accent).child(icon("plus", 16, p.accent))
                        } else {
                            d.bg(p.background)
                                .children(image.map(|image| img(image).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover)))
                        }
                    })
                    .tooltip(crate::ui::tooltip::text(title_of(element)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_asset(group, &element_id, window, cx)))
            });
            let ready = prompted(shot);
            let (dot, label) = if ready {
                (p.success, "ready")
            } else if complete {
                (p.border_strong, "waiting")
            } else {
                (p.accent, "lacking")
            };
            let (edit, toggle) = (part.clone(), part.clone());
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .h(px(ROW))
                .when(index + 1 < shots.len(), |d| d.border_b_1().border_color(p.border))
                .when(!complete, |d| d.bg(p.accent.opacity(0.04)))
                .child(div().w(px(48.)).pl(px(13.)).child(
                    tick(Some(on), complete, 4., p).id(SharedString::from(format!("story-choose-{part}"))).when(complete, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_shots(std::slice::from_ref(&toggle), !on, cx)))
                    }),
                ))
                .child(
                    div()
                        .w(px(136.))
                        .v_flex()
                        .gap(px(4.))
                        .child(div().t_body_strong().text_color(p.primary).child(shot_number(index)))
                        .child(div().t_caption().text_color(p.secondary).truncate().child(meta)),
                )
                .child(div().w(px(172.)).h_flex().gap(px(6.)).children(thumbs))
                .child(div().flex_1().min_w_0().pr(px(40.)).t_caption().line_clamp(2).text_ellipsis().map(|d| {
                    if written.trim().is_empty() {
                        d.text_color(p.disabled).child(t("desktop.canvas.board.waiting"))
                    } else {
                        d.text_color(p.primary).child(written)
                    }
                }))
                .child(
                    div()
                        .w(px(171.))
                        .h_flex()
                        .items_center()
                        .gap(px(6.))
                        .t_caption()
                        .text_color(p.secondary)
                        .child(div().size(px(6.)).rounded_full().bg(dot))
                        .child(t(&format!("desktop.canvas.board.state.{label}"))),
                )
                .child(
                    div().w(px(47.)).child(
                        square(
                            SharedString::from(format!("story-write-{part}")),
                            "edit",
                            28.,
                            t("desktop.canvas.board.writer.edit"),
                            true,
                            p,
                        )
                        .ml(px(-6.))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_writer(&edit, window, cx))),
                    ),
                )
        });
        let rows = div().id("story-prompts").w_full().flex_1().min_h_0().overflow_y_scroll().v_flex().children(rows);
        div()
            .id("story-prompts-pan")
            .size_full()
            .px(px(16.))
            .overflow_x_scroll()
            .child(
                div()
                    .w(px(992.))
                    .max_h(px(room))
                    .v_flex()
                    .border_1()
                    .border_color(p.border)
                    .map(|d| if fits { d.rounded(px(10.)) } else { d.rounded_t(px(10.)).border_b_0() })
                    .child(header)
                    .child(rows),
            )
            .into_any_element()
    }

    pub(super) fn open_writer(&mut self, part: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(image) = self.bind_field((SHOTS, part, "image"), true, window, cx) else { return };
        let Some(video) = self.bind_field((SHOTS, part, "video"), false, window, cx) else { return };
        let Some(sheet) = &mut self.inspector.sheet else { return };
        sheet.cell = None;
        sheet.writer = Some(Writer { image, video, at: BoundsCell::default() });
        cx.notify();
    }

    /// 在分镜图提示词里输入 `@` 时列出可以引用的角色与场景
    pub(super) fn offer_reference(&mut self, source: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.inspector.sheet.as_ref().and_then(|sheet| Some(sheet.writer.as_ref()?.at.clone())) else { return };
        let state = source.read(cx);
        let text = state.value();
        if text.get(..state.cursor()).is_some_and(|before| before.ends_with(['@', '＠'])) {
            self.reference_menu(at.get(), window, cx);
        }
    }

    fn reference_menu(&mut self, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.inspector.active else { return };
        let doc = &edit.value["script"];
        let entries: Vec<_> = progress::elements(doc)
            .map(|element| {
                let element = element.clone();
                let glyph = if string(&element["id"]).starts_with("ch") { "ticket-role" } else { "ticket-scene" };
                self.row_action(glyph, title_of(&element), true, cx, move |this, window, cx| this.insert_reference(&element, window, cx))
            })
            .collect();
        if !entries.is_empty() {
            self.open_entries(entries, 208., at, Some(Place::new(Side::Below, Align::Start, 4.).menu()), window, cx);
        }
    }

    fn insert_reference(&mut self, element: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.script_field().cloned() else { return };
        state.update(cx, |state, cx| {
            let end = state.cursor();
            let text = state.value();
            let typed = text.get(..end).and_then(|before| before.chars().next_back()).filter(|letter| matches!(letter, '@' | '＠'));
            let start = end - typed.map_or(0, char::len_utf8);
            let _ = state.replace_range_with_token(start..end, token(element), window, cx);
        });
        self.field_changed(&state, window, cx);
    }

    pub(super) fn writer_view(&self, sheet: &Sheet, edit: &Edit, p: Palette, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let writer = sheet.writer.as_ref().filter(|_| !sheet.closing)?;
        let doc = &edit.value["script"];
        let index = array(&doc[SHOTS]).iter().position(|shot| id(shot) == writer.image.part)?;
        let saved = t(if edit.saving > 0 || edit.dirty() { "canvasDocument.saving" } else { "desktop.canvas.board.writer.saved" });
        let any = progress::elements(doc).next().is_some();
        let at = writer.at.clone();
        let section = |label: &str, bound: &Bound, copy: &'static str| {
            let written = !bound.synced.trim().is_empty();
            let text = named(doc, &bound.synced);
            div()
                .h_flex()
                .items_center()
                .h(px(32.))
                .gap(px(8.))
                .child(div().t_body_strong().font_weight(FontWeight::SEMIBOLD).child(t(&format!("desktop.canvas.board.writer.{label}"))))
                .when(written, |d| {
                    d.child(
                        div()
                            .h_flex()
                            .items_center()
                            .h(px(20.))
                            .pl(px(4.))
                            .pr(px(8.))
                            .gap(px(4.))
                            .rounded(px(8.))
                            .bg(p.success.opacity(0.12))
                            .t_caption()
                            .text_color(if p.dark { p.success } else { rgb(0x247850) })
                            .child(icon("check-circle", 16, if p.dark { p.success } else { rgb(0x247850) }))
                            .child(t("desktop.canvas.board.writer.done")),
                    )
                })
                .child(div().flex_1())
                .when(copy == "story-copy-image" && any, |d| {
                    let at = at.clone();
                    d.child(
                        link("story-reference", "ticket-role", t("desktop.canvas.board.writer.reference"), 24., true, p)
                            .relative()
                            .on_click(cx.listener(move |this, _, window, cx| this.reference_menu(at.get(), window, cx))),
                    )
                })
                .child(div().t_caption().text_color(p.secondary).child(saved.clone()))
                .child(square(copy, "copy", 24., t("common.copyPrompt"), written, p).when(written, |d| {
                    d.on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        toast::show(cx, t("common.copied"), true);
                    })
                }))
        };
        let area = |bound: &Bound, height: f32| {
            div().relative().w_full().h(px(height)).p(px(2.)).rounded(px(12.)).bg(p.background).t_body().text_color(p.primary).child(
                Textarea::new(&bound.state).appearance(false).bordered(false).h(px(height - 4.)).token(super::super::panel::token_chip),
            )
        };
        let part = writer.image.part.clone();
        let close = cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| this.leave_layer(window, cx));
        let tall = (f32::from(window.viewport_size().height) - 32.).min(676.);
        let panel = div()
            .id("story-writer")
            .w(px(920.))
            .h(px(tall))
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .h(px(56.))
                    .pl(px(16.))
                    .pr(px(12.))
                    .child(div().t_heading().child(t_with("desktop.canvas.board.writer.title", &[("number", (index + 1).to_string())])))
                    .child(
                        div()
                            .id("story-writer-help")
                            .ml(px(8.))
                            .child(icon("help-circle", 16, p.secondary))
                            .tooltip(crate::ui::tooltip::text(t("desktop.canvas.board.writer.help"))),
                    )
                    .child(div().flex_1())
                    .child(square("story-writer-close", "close", 32., t("common.close"), true, p).on_click(close)),
            )
            .child(
                div()
                    .id("story-writer-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .v_flex()
                    .gap(px(4.))
                    .child(section("still", &writer.image, "story-copy-image"))
                    .child(area(&writer.image, 144.).child(writer.at.track()))
                    .child(div().flex_none().h(px(14.)))
                    .child(section("motion", &writer.video, "story-copy-video"))
                    .child(area(&writer.video, 244.)),
            )
            .child(div().h_flex().flex_none().items_center().justify_end().h(px(72.)).px(px(16.)).child(
                press("story-recompose", t("desktop.canvas.board.writer.again"), true, true, p).bg(p.accent).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.edit_script(None, cx, |doc| {
                            if let Some(shot) = doc[SHOTS].as_array_mut().and_then(|shots| shots.iter_mut().find(|shot| id(shot) == part)) {
                                compose::fill(shot, true);
                            }
                        });
                    },
                )),
            ));
        let target = cx.weak_entity();
        Some(
            div()
                .id("story-writer-modal")
                .child(nested(window, p, panel, move |window, cx| {
                    let _ = target.update(cx, |this, cx| this.leave_layer(window, cx));
                }))
                .into_any_element(),
        )
    }
}
