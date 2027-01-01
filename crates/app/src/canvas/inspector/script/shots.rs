//! 第一步：逐镜核对画面、景别、光影、对白、出场与运镜

use super::view::{link, square};
use super::*;
use crate::canvas::photo::bar::choice;
use crate::ui::popup::BoundsCell;
use crate::ui::wash::Wash as _;

const ROW: f32 = 64.;
const TITLE: f32 = 36.;
const TOOLS: f32 = 44.;
/// 列宽合计 992，与弹窗内容同宽
const COLUMNS: [(&str, f32, bool); 9] = [
    ("number", 44., true),
    ("seconds", 48., true),
    ("action", 222., false),
    ("size", 71., true),
    ("light", 110., false),
    ("dialogue", 143., false),
    ("cast", 100., false),
    ("camera", 100., false),
    ("prompt", 110., false),
];
const SIZES: [&str; 8] = ["extremeLong", "long", "full", "medium", "mediumClose", "close", "closeUp", "extremeCloseUp"];

fn cell(width: f32, center: bool, first: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(width))
        .h_full()
        .px(px(if center { 4. } else { 9. }))
        .when(center, |d| d.justify_center())
        .when(!first, |d| d.border_l_1().border_color(p.border))
}

pub(super) fn seconds(shot: &Value) -> i64 {
    shot["seconds"].as_i64().unwrap_or(5)
}

impl Canvas {
    pub(super) fn shots_lead(&self, doc: &Value, p: Palette, cx: &Context<Self>) -> AnyElement {
        let room = array(&doc[SHOTS]).len() < MAX_SHOTS;
        div()
            .h_flex()
            .child(link("story-add", "plus", t("desktop.canvas.board.addShot"), 36., room, p).when(room, |d| {
                d.on_click(cx.listener(|this, _, window, cx| {
                    if let Some(part) = this.add_script_row(SHOTS, None, cx) {
                        this.start_cell(SHOTS, &part, "action", window, cx);
                    }
                }))
            }))
            .into_any_element()
    }

    pub(super) fn shots_page(&self, sheet: &Sheet, doc: &Value, room: f32, p: Palette, cx: &Context<Self>) -> AnyElement {
        let shots = array(&doc[SHOTS]);
        let fits = TITLE + ROW * shots.len() as f32 + 2. <= room;
        let header = div()
            .h_flex()
            .flex_none()
            .h(px(TITLE))
            .rounded_t(px(7.))
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .t_caption_strong()
            .children(COLUMNS.iter().enumerate().map(|(index, &(field, width, center))| {
                cell(width, center, index == 0, p).child(div().truncate().child(t(&format!("desktop.canvas.board.columns.{field}"))))
            }))
            .child(cell(TOOLS, true, false, p).child(t("desktop.canvas.board.columns.tools")));
        let rows = shots.iter().enumerate().map(|(index, shot)| self.shot_row(sheet, doc, shot, index, index + 1 == shots.len(), p, cx));
        let width = COLUMNS.iter().map(|column| column.1).sum::<f32>() + TOOLS;
        let table = div()
            .w(px(width))
            .max_h(px(room))
            .v_flex()
            .border_1()
            .border_color(p.border)
            .map(|d| if fits { d.rounded(px(8.)) } else { d.rounded_t(px(8.)).border_b_0() })
            .child(header)
            .child(div().id("story-shots").w_full().flex_1().min_h_0().overflow_y_scroll().v_flex().children(rows));
        div().id("story-shots-pan").size_full().px(px(16.)).overflow_x_scroll().child(table).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn shot_row(&self, sheet: &Sheet, doc: &Value, shot: &Value, index: usize, last: bool, p: Palette, cx: &Context<Self>) -> AnyElement {
        let part = id(shot).to_owned();
        let target = Row { group: SHOTS, key: part.clone().into(), revision: sheet.revision };
        let mut row = div().h_flex().flex_none().w_full().h(px(ROW)).when(!last, |d| d.border_b_1().border_color(p.border)).t_body();
        for (position, &(field, width, center)) in COLUMNS.iter().enumerate() {
            let base = cell(width, center, position == 0, p);
            let touch = |cell: Div| cell.id(SharedString::from(format!("story-{field}-{part}"))).relative().cursor_pointer().wash(p.alpha1);
            let body = |text: &str, color: Rgba| div().w_full().text_color(color).line_clamp(2).text_ellipsis().child(text.to_owned());
            let empty = || div().text_color(p.tertiary).child("—");
            let built = match field {
                "number" => base.text_color(p.secondary).child((index + 1).to_string()).into_any_element(),
                "seconds" => {
                    let at = BoundsCell::default();
                    let bounds = at.clone();
                    let target = target.clone();
                    touch(base)
                        .child(at.track())
                        .child(format!("{}s", seconds(shot)))
                        .on_click(cx.listener(move |this, _, window, cx| this.seconds_menu(&target, bounds.get(), window, cx)))
                        .into_any_element()
                }
                "size" => {
                    let at = BoundsCell::default();
                    let bounds = at.clone();
                    let target = target.clone();
                    let size = string(&shot["size"]).trim();
                    touch(base)
                        .child(at.track())
                        .child(if size.is_empty() {
                            empty()
                        } else {
                            div()
                                .max_w_full()
                                .h(px(24.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(8.))
                                .bg(p.surface_hover)
                                .t_caption()
                                .text_color(p.secondary)
                                .child(div().truncate().child(size.to_owned()))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| this.size_menu(&target, bounds.get(), window, cx)))
                        .children(self.cell_editor(sheet, SHOTS, &part, "size", (200., 64.), p, cx))
                        .into_any_element()
                }
                "cast" => {
                    let at = BoundsCell::default();
                    let bounds = at.clone();
                    let target = target.clone();
                    let names: Vec<_> = progress::cast(doc, shot).iter().map(title_of).collect();
                    touch(base)
                        .child(at.track())
                        .child(if names.is_empty() { empty() } else { body(&names.join(&text("separator")), p.secondary) })
                        .on_click(cx.listener(move |this, _, window, cx| this.cast_menu(&target, bounds.get(), window, cx)))
                        .into_any_element()
                }
                "prompt" => {
                    let target = target.clone();
                    let written = named(doc, string(&shot["image"]));
                    touch(base)
                        .child(if written.trim().is_empty() {
                            div().text_color(p.disabled).child(t("desktop.canvas.board.waiting"))
                        } else {
                            body(&written, p.secondary)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if target.locate(this).is_some() {
                                this.open_writer(&target.key, window, cx);
                            }
                        }))
                        .into_any_element()
                }
                _ => {
                    let target = target.clone();
                    let value = string(&shot[field]);
                    let shown = if value.trim().is_empty() {
                        empty()
                    } else if field == "dialogue" {
                        let (who, line) = compose::dialogue(value);
                        div()
                            .w_full()
                            .v_flex()
                            .children(who.map(|who| div().t_caption().text_color(p.accent).truncate().child(who.to_owned())))
                            .child(div().w_full().line_clamp(if who.is_some() { 1 } else { 2 }).text_ellipsis().child(line.to_owned()))
                    } else {
                        body(value, if field == "action" { p.primary } else { p.secondary })
                    };
                    let size = (width.max(240.) + 2., 128.);
                    touch(base)
                        .cursor_text()
                        .child(shown)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if target.locate(this).is_some() {
                                this.start_cell(SHOTS, &target.key, field, window, cx);
                            }
                        }))
                        .children(self.cell_editor(sheet, SHOTS, &part, field, size, p, cx))
                        .into_any_element()
                }
            };
            row = row.child(built);
        }
        let at = BoundsCell::default();
        let bounds = at.clone();
        row.child(
            cell(TOOLS, true, false, p).child(
                square(SharedString::from(format!("story-more-{part}")), "more-dots", 24., t("common.more"), true, p)
                    .child(at.track())
                    .on_click(cx.listener(move |this, _, window, cx| this.shot_menu(&target, bounds.get(), window, cx))),
            ),
        )
        .into_any_element()
    }

    fn script_doc(&self) -> Option<&Value> {
        let sheet = self.inspector.sheet.as_ref()?;
        self.inspector.active.as_ref().filter(|edit| sheet.matches(edit)).map(|edit| &edit.value["script"])
    }

    fn seconds_menu(&mut self, target: &Row, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shot) = target.locate(self).and_then(|row| self.script_doc()?[SHOTS].get(row)) else { return };
        let now = seconds(shot);
        let entries = (2..=15)
            .map(|count| {
                let target = target.clone();
                choice(t_with("composer.seconds", &[("seconds", count.to_string())]), count == now, cx, move |this: &mut Self, _, cx| {
                    let Some(row) = target.locate(this) else { return };
                    this.edit_script(None, cx, |doc| doc[SHOTS][row]["seconds"] = json!(count));
                })
            })
            .collect();
        self.open_entries(entries, 128., at, Some(Place::new(Side::Below, Align::Start, 4.).menu()), window, cx);
    }

    fn size_menu(&mut self, target: &Row, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shot) = target.locate(self).and_then(|row| self.script_doc()?[SHOTS].get(row)) else { return };
        let now = string(&shot["size"]).trim().to_owned();
        let mut entries: Vec<_> = SIZES
            .iter()
            .map(|size| {
                let target = target.clone();
                let word = t(&format!("desktop.canvas.board.size.{size}"));
                let on = word == now;
                choice(word.clone(), on, cx, move |this: &mut Self, _, cx| {
                    let Some(row) = target.locate(this) else { return };
                    this.edit_script(None, cx, |doc| doc[SHOTS][row]["size"] = json!(word));
                })
            })
            .collect();
        let target = target.clone();
        entries.push(menu::Entry::Separator);
        entries.push(self.row_action("pencil", t("desktop.canvas.board.size.custom"), true, cx, move |this, window, cx| {
            if target.locate(this).is_some() {
                // 菜单关闭时会收回焦点，输入框在它之后打开
                let key = target.key.clone();
                cx.defer_in(window, move |this, window, cx| this.start_cell(SHOTS, &key, "size", window, cx));
            }
        }));
        self.open_entries(entries, 168., at, Some(Place::new(Side::Below, Align::Start, 4.).menu()), window, cx);
    }

    /// 出场的场景单选、角色多选，选择角色时菜单保持打开
    fn cast_menu(&mut self, target: &Row, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.script_doc() else { return };
        let Some(shot) = target.locate(self).and_then(|row| doc[SHOTS].get(row)) else { return };
        let here = string(&shot["scene"]).to_owned();
        let mut entries = vec![menu::Entry::head(t("canvas.script.scenes"))];
        let none = json!({"id":"","name":text("noScene")});
        for scene in std::iter::once(&none).chain(array(&doc[SCENES])) {
            let target = target.clone();
            let value = id(scene).to_owned();
            entries.push(choice(title_of(scene), value == here, cx, move |this: &mut Self, _, cx| {
                let Some(row) = target.locate(this) else { return };
                this.edit_script(None, cx, |doc| assign(doc, row, SCENES, &value));
            }));
        }
        let people = array(&doc[PEOPLE]);
        if !people.is_empty() {
            entries.push(menu::Entry::Separator);
            entries.push(menu::Entry::head(t("canvas.script.characters")));
        }
        for person in people {
            let (name, value) = (title_of(person), id(person).to_owned());
            let canvas = cx.weak_entity();
            let part = target.key.clone();
            entries.push(menu::Entry::Custom(std::rc::Rc::new(move |_, cx, _| {
                let p = cx.theme();
                let on = canvas.upgrade().is_some_and(|canvas| {
                    let doc = canvas.read(cx).script_doc();
                    let shot = doc.and_then(|doc| array(&doc[SHOTS]).iter().find(|shot| id(shot) == part.as_ref()));
                    shot.is_some_and(|shot| array(&shot[PEOPLE]).iter().any(|cast| *cast == value))
                });
                let (canvas, part, value) = (canvas.clone(), part.clone(), value.clone());
                menu::row(SharedString::from(format!("story-cast-{value}")), p, false)
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .when(on, |d| d.child(icon("check", 16, p.primary)))
                    .on_click(move |_, _, cx| {
                        let _ = canvas.update(cx, |this, cx| {
                            this.edit_script(None, cx, |doc| {
                                let row = array(&doc[SHOTS]).iter().position(|shot| id(shot) == part.as_ref());
                                if let Some(row) = row {
                                    assign(doc, row, PEOPLE, &value);
                                }
                            });
                        });
                    })
                    .into_any_element()
            })));
        }
        self.open_entries(entries, 208., at, Some(Place::new(Side::Below, Align::Start, 4.).menu()), window, cx);
    }

    fn shot_menu(&mut self, target: &Row, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = target.locate(self) else { return };
        let count = self.script_doc().map_or(0, |doc| array(&doc[SHOTS]).len());
        let shift = |glyph, label: &str, enabled, step: isize| {
            let target = target.clone();
            self.row_action(glyph, text(label), enabled, cx, move |this, _, cx| {
                let Some(row) = target.locate(this) else { return };
                this.edit_script(None, cx, |doc| {
                    if let Some(shots) = doc[SHOTS].as_array_mut()
                        && let Some(next) = row.checked_add_signed(step).filter(|next| *next < shots.len())
                    {
                        shots.swap(row, next);
                    }
                });
            })
        };
        let (insert, delete) = (target.clone(), target.clone());
        let entries = vec![
            shift("chevron-up", "moveUp", row > 0, -1),
            shift("chevron-down", "moveDown", row + 1 < count, 1),
            self.row_action("plus", text("insertBelow"), count < MAX_SHOTS, cx, move |this, window, cx| {
                let Some(row) = insert.locate(this) else { return };
                if let Some(part) = this.add_script_row(SHOTS, Some(row), cx) {
                    cx.defer_in(window, move |this, window, cx| this.start_cell(SHOTS, &part, "action", window, cx));
                }
            }),
            menu::Entry::Separator,
            self.row_action("delete", t("common.delete"), count > 1, cx, move |this, _, cx| {
                let Some(row) = delete.locate(this) else { return };
                this.edit_script(None, cx, |doc| remove(doc, SHOTS, row));
            }),
        ];
        self.open_entries(entries, 176., at, None, window, cx);
    }
}
