//! 整组选中画框时的工具条与菜单

use super::*;
use crate::canvas::edit::Arrange;
use crate::canvas::manage::frames::frame_color;
use crate::canvas::manage::grids::{Grid, RATIOS, SHAPES};
use crate::canvas::photo::bar::{action, choice};
use crate::ui::menu::{self, MenuView};
use crate::ui::popup::{Align, Place, Side};
use node::{BarButton, HEIGHT};

/// 工具条底边与画框顶边的距离，中间为画框的标签
const GAP: f32 = 56.;
const GRID_GAP: f32 = 64.;
/// 拼接图片长边的千像素数
const SIZES: [u32; 3] = [1, 2, 4];

fn dot(color: Rgba, side: f32) -> Div {
    div().size(px(side)).flex_none().rounded_full().bg(color)
}

impl Canvas {
    fn picked_frame(&self) -> Option<&Value> {
        let id = self.manage.picked.as_deref()?;
        self.frames.iter().find(|frame| key(frame) == id)
    }

    fn open_frame_menu(&mut self, entries: Vec<menu::Entry>, width: f32, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|_| MenuView::new(entries, width));
        self.show_inspector_menu(at, view, window, cx);
        self.inspector.menu_place = Some(Place::new(Side::Below, Align::Start, 8.).menu());
    }

    fn color_entries(&self, frame: &Value, cx: &Context<Self>) -> Vec<menu::Entry> {
        let current = frame["color"].as_u64().unwrap_or_default();
        (0..7)
            .map(|index| {
                let (target, id) = (cx.weak_entity(), key(frame).to_owned());
                let item = menu::Item::new(t(&format!("canvas.frames.colors.{index}")), move |_, cx| {
                    let _ = target.update(cx, |this, cx| {
                        if index != current {
                            this.change(json!({"frames":[{"key":id,"color":index,"expect":{"color":current}}]}), cx);
                        }
                    });
                });
                let color = frame_color(&json!({"color":index}));
                menu::Entry::Item(item.leading(move |_| dot(color, 16.).into_any_element()).checked(index == current))
            })
            .collect()
    }

    fn arrange_entries(&self, id: &str, cx: &Context<Self>) -> Vec<menu::Entry> {
        let entry = |label: String, how: Arrange| {
            let target = cx.weak_entity();
            menu::Entry::Item(menu::Item::new(label, move |_, cx| {
                let _ = target.update(cx, |this, cx| this.arrange(how.clone(), cx));
            }))
        };
        let grid = |columns| Arrange::Grid(id.to_owned(), columns);
        let mut entries = vec![
            entry(t("desktop.canvas.group.byWires"), Arrange::Frame(id.to_owned())),
            entry(t("desktop.canvas.group.auto"), grid(0)),
            menu::Entry::Separator,
        ];
        entries.extend((2..=5).map(|n| entry(t_with("desktop.canvas.group.columns", &[("count", n.to_string())]), grid(n))));
        entries.extend([
            menu::Entry::Separator,
            entry(t("desktop.canvas.group.row"), grid(usize::MAX)),
            entry(t("desktop.canvas.group.column"), grid(1)),
        ]);
        entries
    }

    /// 在分镜组的设置上改动一项
    fn grid_choice(&self, id: &str, label: String, checked: bool, cx: &Context<Self>, edit: impl Fn(&mut Grid) + 'static) -> menu::Entry {
        let id = id.to_owned();
        choice(label, checked, cx, move |this: &mut Self, _, cx| {
            if let Some(mut grid) = this.grid(&id).cloned() {
                edit(&mut grid);
                this.set_grid(&id, grid, cx);
            }
        })
    }

    /// 画框标签与边缘的右键菜单
    pub(in crate::canvas) fn frame_menu(&mut self, id: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self.frames.iter().find(|frame| key(frame) == id) else { return };
        let (locked, folded) = (frame["locked"] == true, frame["collapsed"] == true);
        let open = !locked && !folded && !self.auto;
        let grid = self.grid(id).is_some();
        let full = !self.grid_members(id).is_empty();
        let target = || id.to_owned();
        let mut entries = vec![
            action("edit", t("canvas.frames.rename"), true, cx, {
                let id = target();
                move |_: &mut Self, window, cx| {
                    let id = id.clone();
                    cx.defer_in(window, move |this, window, cx| this.rename_frame(&id, window, cx));
                }
            }),
            menu::Entry::Submenu {
                icon: Some("palette"),
                label: t("canvas.frames.color").into(),
                trail: None,
                width: 176.,
                entries: self.color_entries(frame, cx),
            },
        ];
        if open && full && !grid {
            entries.push(menu::Entry::Submenu {
                icon: Some("grid-view"),
                label: t("desktop.canvas.group.arrange").into(),
                trail: None,
                width: 176.,
                entries: self.arrange_entries(id, cx),
            });
        }
        entries.push(menu::Entry::Separator);
        entries.push(action("copy", t("canvas.menu.copy"), full, cx, {
            let id = target();
            move |this: &mut Self, _, cx| this.copy_pieces(Some(&id), cx)
        }));
        entries.push(if folded {
            action("expand", t("canvas.frames.expand"), true, cx, {
                let id = target();
                move |this: &mut Self, _, cx| this.fold_frame(&id, false, cx)
            })
        } else {
            action("shrink", t("canvas.frames.collapse"), true, cx, {
                let id = target();
                move |this: &mut Self, _, cx| this.fold_frame(&id, true, cx)
            })
        });
        let (glyph, label) = if locked { ("unlock", "canvas.frames.unlock") } else { ("lock", "canvas.frames.lock") };
        entries.push(action(glyph, t(label), true, cx, {
            let id = target();
            move |this: &mut Self, _, cx| {
                this.change(json!({"frames":[{"key":id,"locked":!locked,"expect":{"locked":locked}}]}), cx);
            }
        }));
        entries.push(menu::Entry::Separator);
        if grid {
            entries.push(action("square-dashed", t("desktop.canvas.group.toPlain"), open, cx, {
                let id = target();
                move |this: &mut Self, _, cx| this.drop_grid(&id, cx)
            }));
        } else if self.can_grid(id) {
            entries.push(action("story-group", t("desktop.canvas.group.toGrid"), true, cx, {
                let id = target();
                move |this: &mut Self, _, cx| this.make_grid(&id, cx)
            }));
        }
        entries.push(action("ungroup-items", t("canvas.frames.remove"), true, cx, {
            let id = target();
            move |this: &mut Self, _, cx| this.remove_frame(&id, cx)
        }));
        self.open_frame_menu(entries, 232., Bounds::new(at, size(px(1.), px(1.))), window, cx);
    }

    fn frame_buttons(&self, frame: &Value) -> Vec<Vec<BarButton>> {
        let id = key(frame).to_owned();
        let members = self.grid_members(&id);
        let empty = members.is_empty();
        let drafts: Vec<_> = members
            .iter()
            .filter(|id| self.node(id).is_some_and(|node| node["kind"] == "draft" && node["bypass"] != true && !self.in_run(key(node))))
            .cloned()
            .collect();
        let mut save = BarButton::new("frame-download", "download", t("canvas.frames.download"), {
            let members = members.clone();
            move |this, _, _, cx| this.download_nodes(&members, cx)
        });
        save.icon_only = true;
        save.disabled = !self.can_download(&members);
        let ungroup = || {
            let id = id.clone();
            BarButton::new("frame-ungroup", "ungroup-items", t("desktop.canvas.group.ungroup"), move |this, _, _, cx| {
                this.remove_frame(&id, cx);
            })
        };
        if let Some(grid) = self.grid(&id) {
            return self.grid_buttons(&id, grid, empty, ungroup(), save);
        }
        let open = self.frame_open(&id);
        let mut color = BarButton::new("frame-color", "palette", t("canvas.frames.color"), |this, at, window, cx| {
            let Some(frame) = this.picked_frame() else { return };
            let entries = this.color_entries(frame, cx);
            this.open_frame_menu(entries, 176., at, window, cx);
        });
        color.icon_only = true;
        color.dot = Some(frame_color(frame));
        let mut arrange = BarButton::new("frame-arrange", "grid-view", t("desktop.canvas.group.arrange"), {
            let id = id.clone();
            move |this, at, window, cx| {
                let entries = this.arrange_entries(&id, cx);
                this.open_frame_menu(entries, 176., at, window, cx);
            }
        });
        arrange.icon_only = true;
        arrange.menu = true;
        arrange.disabled = empty || !open || self.auto;
        let mut run = BarButton::new("frame-run", "play-line", t("desktop.canvas.group.run"), {
            let drafts = drafts.clone();
            move |this, _, _, cx| this.plan_nodes(drafts.clone(), cx)
        });
        run.disabled = drafts.is_empty() || self.busy;
        let mut middle = vec![run];
        // 全部为视频的组用于剪辑，不存为模板，也不转为分镜组
        let clips = !empty && members.iter().all(|id| self.node(id).is_some_and(|node| media(node) == "video"));
        if !clips {
            let mut template = BarButton::new("frame-template", "toolbox", t("desktop.canvas.group.toToolbox"), {
                let id = id.clone();
                move |this, _, _, cx| this.save_template(Some(&id), cx)
            });
            template.disabled = empty;
            let mut convert = BarButton::new("frame-to-grid", "story-group", t("desktop.canvas.group.toGrid"), {
                let id = id.clone();
                move |this, _, _, cx| this.make_grid(&id, cx)
            });
            convert.disabled = !self.can_grid(&id);
            middle.extend([template, convert]);
        }
        middle.push(ungroup());
        let mut cut = BarButton::new("frame-cut", "clapperboard", t("desktop.canvas.group.toCut"), move |this, _, window, cx| {
            let clips = this.clips_for(Some(&id));
            if clips.is_empty() {
                return toast::error(cx, t("desktop.canvas.group.noClips"));
            }
            this.open_cut(Some(clips), window, cx);
        });
        cut.primary = true;
        vec![vec![color, arrange], middle, vec![save, cut]]
    }

    fn grid_buttons(&self, id: &str, grid: &Grid, empty: bool, ungroup: BarButton, save: BarButton) -> Vec<Vec<BarButton>> {
        let menu =
            |name: &'static str, glyph: &'static str, label: String, build: fn(&Self, &str, &Grid, &Context<Self>) -> Vec<menu::Entry>| {
                let id = id.to_owned();
                let mut button = BarButton::new(name, glyph, label, move |this, at, window, cx| {
                    let Some(grid) = this.grid(&id) else { return };
                    let entries = build(this, &id, grid, cx);
                    this.open_frame_menu(entries, 176., at, window, cx);
                });
                button.menu = true;
                button
            };
        let shape = [("columns", grid.columns.to_string()), ("rows", grid.rows.to_string())];
        let ratio = menu("grid-ratio", "ratio-wide", grid.ratio.clone(), |this, id, grid, cx| {
            let entry = |ratio: &'static str| {
                this.grid_choice(id, ratio.to_owned(), grid.ratio == ratio, cx, move |grid| ratio.clone_into(&mut grid.ratio))
            };
            RATIOS.into_iter().map(entry).collect()
        });
        let shape = menu("grid-shape", "grid-cells", t_with("desktop.canvas.group.shape", &shape), |this, id, grid, cx| {
            let entry = |(columns, rows): (usize, usize)| {
                let on = (grid.columns, grid.rows) == (columns, rows);
                this.grid_choice(id, format!("{columns}×{rows}"), on, cx, move |grid| (grid.columns, grid.rows) = (columns, rows))
            };
            SHAPES.into_iter().map(entry).collect()
        });
        let size = format!("{}K", grid.size);
        let mut join = menu("grid-join", "layers", t_with("desktop.canvas.group.join", &[("size", size)]), |this, id, grid, cx| {
            let target = id.to_owned();
            let mut entries = vec![
                action("layers", t("desktop.canvas.group.joinNow"), true, cx, move |this: &mut Self, _, cx| this.join_grid(&target, cx)),
                menu::Entry::Separator,
            ];
            let entry = |size: u32| this.grid_choice(id, format!("{size}K"), grid.size == size, cx, move |grid| grid.size = size);
            entries.extend(SIZES.map(entry));
            entries
        });
        join.disabled = !self.can_join(id);
        let mut numbers = BarButton::new("grid-numbers", "list-ordered", t("desktop.canvas.group.numbers"), {
            let id = id.to_owned();
            move |this, _, _, cx| {
                if let Some(mut grid) = this.grid(&id).cloned() {
                    grid.numbers = !grid.numbers;
                    this.set_grid(&id, grid, cx);
                }
            }
        });
        numbers.checked = grid.numbers;
        let mut clear = BarButton::new("grid-clear", "delete", t("desktop.canvas.group.clear"), |this, at, window, cx| {
            this.ask_remove(at.bottom_left(), window, cx);
        });
        clear.disabled = empty;
        let mut plain = BarButton::new("grid-plain", "square-dashed", t("desktop.canvas.group.toPlain"), {
            let id = id.to_owned();
            move |this, _, _, cx| this.drop_grid(&id, cx)
        });
        plain.disabled = !self.frame_open(id);
        vec![vec![ratio, shape], vec![join, numbers, clear], vec![plain, ungroup], vec![save]]
    }

    /// 镜头移到画框，上方留出标签与工具条
    pub(in crate::canvas) fn show_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(r) = self.frame_boxes.get(id).copied() else { return };
        let mut area = self.overlay_area();
        let top = (GRID_GAP + HEIGHT + 2. * frame::INSET - area.y).max(0.) + area.y;
        area.h -= top - area.y;
        area.y = top;
        let scale = ((area.w - 64.) / r.w).min((area.h - 16.) / r.h).clamp(0.05, 1.);
        let x = area.x + (area.w - r.w * scale) / 2. - r.x * scale;
        let y = area.y + (area.h - r.h * scale) / 2. - r.y * scale;
        self.glide_to(((x, y), scale), cx);
    }

    pub(in crate::canvas) fn frame_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tools_hidden() || self.panel.is_some() || !self.owner() || !self.realtime() || self.hand || self.space || self.commenting()
        {
            return None;
        }
        let frame = self.picked_frame()?;
        let id = key(frame);
        if matches!(&self.manage.rename, Some((Panel::Frame, renamed, _)) if renamed == id) {
            return None;
        }
        let r = self.frame_boxes.get(id)?;
        let (x, y) = self.screen(r.x, r.y);
        let rect = Rect { x, y, w: r.w * self.scale, h: r.h * self.scale };
        if !rect.overlaps(Rect { x: 0., y: 0., w: self.size.0, h: self.size.1 }) {
            return None;
        }
        let gap = if self.grid(id).is_some() { GRID_GAP } else { GAP };
        let name = SharedString::from(format!("frame-bar-{id}"));
        Some(self.button_bar(name, self.frame_buttons(frame), rect, rect.y - gap - HEIGHT, window, cx))
    }
}
