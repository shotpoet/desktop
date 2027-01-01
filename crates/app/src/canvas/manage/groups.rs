//! 编组的可见性、成员选择与节点标签菜单

mod members;
mod menu;
mod panel;
use super::*;
use crate::canvas::{panels::row, surface::named_tool};
use crate::ui::wash::Wash as _;
pub(in crate::canvas) use members::{Changes, same_group};
pub(in crate::canvas) use menu::Menu;

fn changed_members(group: &Value, selected: &[&str], adding: bool) -> Option<Value> {
    let before = array(&group["members"]);
    let mut after = before.to_vec();
    if adding {
        after.extend(selected.iter().filter(|id| !before.iter().any(|s| s == **id)).map(|id| json!(id)));
    } else {
        after.retain(|id| !selected.iter().any(|s| id == *s));
    }
    (after.len() != before.len()).then(|| json!({"members":after, "expect":before}))
}

impl Canvas {
    pub(in crate::canvas) fn group_tags(&self, groups: &[&Value], room: f32, p: Palette, cx: &Context<Self>) -> Div {
        let mut tags = div().h_flex().flex_none().items_center().cursor_default();
        let shown =
            if groups.len() <= 3 && groups.len() as f32 * 16. <= room { groups.len() } else { ((room - 24.) / 16.).clamp(0., 3.) as usize };
        for g in groups.iter().take(shown) {
            let id = key(g).to_owned();
            let color = live::group_color(g["color"].as_u64().unwrap_or_default() as usize, p);
            let mut tag = div()
                .id(SharedString::from(format!("group-tag-{id}")))
                .w(px(16.))
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .wash(p.surface_hover)
                .tooltip(ui::tooltip::text(g["name"].as_str().unwrap_or_default().to_owned()))
                .child(div().size(px(8.)).rounded_full().bg(color));
            for button in [MouseButton::Left, MouseButton::Right] {
                let id = id.clone();
                tag = tag.on_mouse_down(
                    button,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.show_group_actions(&id, event.position, window, cx);
                    }),
                );
            }
            tags = tags.child(tag);
        }
        if groups.len() > shown {
            let names = groups.iter().filter_map(|g| g["name"].as_str()).collect::<Vec<_>>().join(", ");
            tags = tags.child(
                div()
                    .id("more-node-groups")
                    .px(px(3.))
                    .t_caption()
                    .text_color(p.tertiary)
                    .cursor_pointer()
                    .tooltip(ui::tooltip::text(names))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_panel(Panel::Groups, window, cx);
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(format!("+{}", groups.len() - shown)),
            );
        }
        tags
    }

    pub(in crate::canvas) fn sync_group_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Group) {
            self.manage.group = None;
        } else if !self.group_menu_valid() {
            self.manage.group = None;
            self.panel = None;
            self.anchor = None;
            toast::error(cx, t("canvas.history.changed"));
        }
        // 面板关闭时输入框可能已离开视图，不能依赖失焦事件来保留名称
        if !self.groups_open() && matches!(self.manage.rename, Some((Panel::Groups, _, _))) {
            self.retain_rename(None, cx);
            self.manage.rename = None;
        }
        if !self.groups_open() {
            self.manage.created = None;
        } else if self.group_panel_rect().is_some()
            && let Some(id) = self.manage.created.take()
            && !self.read_only
            && self.manage.rename.is_none()
            && let Some(g) = self.groups.iter().find(|g| key(g) == id)
        {
            let name = g["name"].as_str().unwrap_or_default().to_owned();
            self.start_rename(Panel::Groups, id, name, window, cx);
            self.manage.group_scroll.scroll_to_bottom();
        }
        if let Some((Panel::Groups, id, _)) = &self.manage.rename
            && !self.groups.iter().any(|g| key(g) == id)
        {
            self.manage.rename = None;
            self.focus.focus(window, cx);
            toast::error(cx, t("canvas.history.changed"));
        }
    }

    pub(in crate::canvas) fn show_group_actions(&mut self, id: &str, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let group = if id == "ungrouped" {
            Menu::Ungrouped
        } else {
            let Some(group) = self.groups.iter().find(|g| key(g) == id).cloned() else { return };
            Menu::One(group)
        };
        if self.commenting() {
            self.choose_pointer(false, cx);
        }
        self.focus.focus(window, cx);
        self.manage.group = Some(group);
        self.panel = Some(Panel::Group);
        self.anchor = Some(self.local(pos));
        cx.notify();
    }

    fn group_selection(&self) -> Vec<&str> {
        self.selected.iter().filter_map(|id| self.node(id)).filter(|n| n["kind"] != "draft").map(key).collect()
    }

    fn visible_members(&self, group: &Value) -> Vec<String> {
        array(&group["members"]).iter().filter_map(Value::as_str).filter(|key| self.boxes.contains_key(*key)).map(str::to_owned).collect()
    }

    fn shown(&self, group: &Value) -> bool {
        self.manage.solo.as_deref().map_or(group["hidden"] != true, |id| id == key(group))
    }

    fn toggle_group(&mut self, group: &Value, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if !self.groups.contains(group) {
            return toast::error(cx, t("canvas.history.changed"));
        }
        let hidden = self.shown(group);
        self.manage.solo = None;
        self.relayout();
        if (group["hidden"] == true) != hidden {
            self.send(Method::PATCH, format!("/api/canvas/groups/{}", key(group)), json!({"hidden":hidden}), cx);
        }
        cx.notify();
    }

    fn solo_group(&mut self, id: &str, cx: &mut Context<Self>) {
        self.manage.solo = (self.manage.solo.as_deref() != Some(id)).then(|| id.to_owned());
        self.relayout();
        cx.notify();
    }

    pub(in crate::canvas) fn group_actions(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let ungrouped;
        let g = match self.manage.group.as_ref() {
            Some(Menu::One(g)) => g,
            Some(Menu::Add(_)) => return self.group_picker(cx),
            Some(Menu::Ungrouped) => {
                ungrouped = json!({"key":"ungrouped", "members":self.group_members().1, "hidden":self.manage.hide_ungrouped});
                &ungrouped
            }
            None => return div(),
        };
        let id = key(g).to_owned();
        let virtual_group = id == "ungrouped";
        let members = self.visible_members(g);
        let solo = self.manage.solo.as_deref() == Some(id.as_str());
        let mut items = div().v_flex().flex_none().gap(px(2.)).child(
            row(
                "tag-solo",
                "zoom-focus",
                t(if solo {
                    "canvas.groups.showEverything"
                } else if virtual_group {
                    "canvas.groups.onlyUngrouped"
                } else {
                    "canvas.groups.onlyThis"
                }),
                p,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    this.panel = None;
                    this.solo_group(&id, cx);
                }
            })),
        );
        if !self.read_only || virtual_group {
            let (icon, label) = if self.shown(g) { ("eye-off", "canvas.groups.hide") } else { ("eye", "canvas.groups.show") };
            let g = g.clone();
            items = items.child(row("tag-hide", icon, t(label), p).on_click(cx.listener(move |this, _, _, cx| {
                this.panel = None;
                if virtual_group {
                    this.toggle_ungrouped(cx);
                } else {
                    this.toggle_group(&g, cx);
                }
            })));
        }
        items = items.child(
            row("tag-select", "cursor", t_with("canvas.menu.selectMembers", &[("count", members.len().to_string())]), p)
                .when(members.is_empty(), |r| r.opacity(0.45).cursor_default())
                .when(!members.is_empty(), |r| r.on_click(cx.listener(move |this, _, _, cx| this.select(members.clone(), cx)))),
        );
        if self.read_only || virtual_group {
            return items;
        }
        items = items.child(div().h(px(1.)).bg(p.border).my(px(3.)));
        let selection = self.group_selection();
        for add in [true, false] {
            if let Some(body) = changed_members(g, &selection, add) {
                let (glyph, label) = member_label(&body, add);
                let group = g.clone();
                items = items.child(row(glyph, glyph, label, p).on_click(cx.listener(move |this, _, _, cx| {
                    this.panel = None;
                    this.change_group(&group, &body, cx);
                })));
            }
        }
        let name = g["name"].as_str().unwrap_or_default().to_owned();
        let clear = json!({"members":[],"expect":g["members"]});
        let group = g.clone();
        items
            .child(row("tag-rename", "edit", t("canvas.groups.rename"), p).on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| {
                    this.show_groups();
                    this.start_rename(Panel::Groups, id.clone(), name.clone(), window, cx);
                }
            })))
            .child(row("tag-delete", "close", t("canvas.groups.delete"), p).on_click(cx.listener(move |this, _, _, cx| {
                this.panel = None;
                this.change_group(&group, &clear, cx);
            })))
    }

    pub(in crate::canvas) fn show_all_groups(&mut self, cx: &mut Context<Self>) {
        self.manage.solo = None;
        self.manage.hide_ungrouped = false;
        self.relayout();
        if !self.read_only {
            for g in self.groups.clone().iter().filter(|g| g["hidden"] == true) {
                self.send(Method::PATCH, format!("/api/canvas/groups/{}", key(g)), json!({"hidden":false}), cx);
            }
        }
        cx.notify();
    }

    pub(in crate::canvas) fn group_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let filtering = self.manage.solo.is_some()
            || self.manage.hide_ungrouped
            || (!self.read_only && self.groups.iter().any(|g| g["hidden"] == true));
        let mut list = div().v_flex().gap(px(4.)).flex_none().child(
            div()
                .h_flex()
                .flex_wrap()
                .gap(px(4.))
                .when(!self.read_only, |line| {
                    line.child(
                        button::outline("create-group", t("canvas.menu.newGroup"))
                            .small()
                            .icon("plus")
                            .on_click(cx.listener(|this, _, _, cx| this.group(false, cx))),
                    )
                })
                .when(filtering, |line| {
                    line.child(button::outline("show-all-groups", t("canvas.groups.showAll")).small().on_click(cx.listener(
                        |this, _, _, cx| {
                            this.show_all_groups(cx);
                        },
                    )))
                }),
        );
        if self.groups.is_empty() && !self.read_only {
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .t_small()
                    .text_color(p.secondary)
                    .child(t_with("canvas.groups.empty", &[("keys", "⌘ / Ctrl + G".into())])),
            );
        }
        let selection = self.group_selection();
        let (members, loose) = self.group_members();
        let compact = self.group_panel_rect().is_some_and(|rect| rect.w < panel::WIDTH);
        for g in &self.groups {
            let id = key(g).to_owned();
            let tool_id = |action: &str| SharedString::from(format!("group-{}-{action}", key(g)));
            let name = g["name"].as_str().unwrap_or_default().to_owned();
            let count = array(&g["members"]).iter().filter_map(Value::as_str).filter(|id| members.contains(*id)).count();
            let shown = self.shown(g);
            let solo = self.manage.solo.as_deref() == Some(&id);
            let mut line = div().h_flex().items_center().flex_none().when(!self.read_only, |line| {
                line.child(
                    tool(
                        tool_id("visible"),
                        if shown { "eye" } else { "eye-off" },
                        if shown { "canvas.groups.hide" } else { "canvas.groups.show" },
                        shown,
                        p,
                    )
                    .w(px(26.))
                    .on_click(cx.listener({
                        let g = g.clone();
                        move |this, _, _, cx| this.toggle_group(&g, cx)
                    })),
                )
            });
            if let Some(editor) = self.rename_field(Panel::Groups, &id, window, cx) {
                list = list.child(line.child(div().flex_1().min_w_0().child(editor)));
                continue;
            }
            let label =
                div().id(tool_id("name")).min_w_0().t_body().truncate().child(name.clone()).tooltip(ui::tooltip::text(name.clone())).when(
                    !self.read_only,
                    |label| {
                        label.on_click(cx.listener({
                            let id = id.clone();
                            let name = name.clone();
                            move |this, event: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                if event.click_count() == 2 && !this.read_only {
                                    this.start_rename(Panel::Groups, id.clone(), name.clone(), window, cx);
                                }
                            }
                        }))
                    },
                );
            line = line
                .child(
                    div()
                        .id(tool_id("members"))
                        .flex_1()
                        .min_w_0()
                        .pr(px(6.))
                        .h_flex()
                        .gap(px(4.))
                        .items_center()
                        .when(!shown, |d| d.text_color(p.tertiary))
                        .child(
                            div()
                                .size(px(8.))
                                .flex_none()
                                .rounded_full()
                                .bg(live::group_color(g["color"].as_u64().unwrap_or_default() as usize, p))
                                .when(!shown, |d| d.opacity(0.35)),
                        )
                        .child(label)
                        .child(div().flex_1())
                        .child(div().flex_none().t_small().text_color(p.tertiary).child(count.to_string()))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener({
                                let id = id.clone();
                                move |this, event: &MouseDownEvent, window, cx| {
                                    this.show_group_actions(&id, event.position, window, cx);
                                    cx.stop_propagation();
                                }
                            }),
                        )
                        .when(!self.read_only, |row| {
                            row.cursor_pointer().on_click(cx.listener({
                                let g = g.clone();
                                move |this, _, _, cx| this.toggle_group(&g, cx)
                            }))
                        }),
                )
                .child(
                    tool(
                        tool_id("solo"),
                        "zoom-focus",
                        if solo { "canvas.groups.showEverything" } else { "canvas.groups.onlyThis" },
                        solo,
                        p,
                    )
                    .w(px(26.))
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| this.solo_group(&id, cx)
                    })),
                );
            if self.read_only {
                list = list.child(line);
                continue;
            }
            if compact {
                let more = tool(tool_id("more"), "more", "canvas.tools.title", false, p).w(px(26.)).on_click(
                    cx.listener(move |this, event: &ClickEvent, window, cx| this.show_group_actions(&id, event.position(), window, cx)),
                );
                list = list.child(line.child(more));
                continue;
            }
            for add in [true, false] {
                if let Some(body) = changed_members(g, &selection, add) {
                    let (glyph, label) = member_label(&body, add);
                    let group = g.clone();
                    line = line.child(
                        named_tool(tool_id(glyph), glyph, label, false, p)
                            .w(px(26.))
                            .on_click(cx.listener(move |this, _, _, cx| this.change_group(&group, &body, cx))),
                    );
                }
            }
            let clear = json!({"members":[],"expect":g["members"]});
            let group = g.clone();
            list = list.child(
                line.child(tool(tool_id("rename"), "edit", "canvas.groups.rename", false, p).w(px(26.)).on_click(
                    cx.listener(move |this, _, window, cx| this.start_rename(Panel::Groups, id.clone(), name.clone(), window, cx)),
                ))
                .child(
                    tool(tool_id("delete"), "close", "canvas.groups.delete", false, p)
                        .w(px(26.))
                        .on_click(cx.listener(move |this, _, _, cx| this.change_group(&group, &clear, cx))),
                ),
            );
        }
        let solo = self.manage.solo.as_deref() == Some("ungrouped");
        let hidden = self.manage.solo.as_ref().map_or(self.manage.hide_ungrouped, |_| !solo);
        if loose.is_empty() && !self.manage.hide_ungrouped && !solo {
            return list;
        }
        let count = loose.len();
        list.child(
            div()
                .h_flex()
                .items_center()
                .child(
                    tool("show-ungrouped", if hidden { "eye-off" } else { "eye" }, "canvas.groups.ungrouped", false, p)
                        .w(px(26.))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_ungrouped(cx))),
                )
                .child(
                    div()
                        .id("ungrouped-members")
                        .flex_1()
                        .min_w_0()
                        .mx(px(6.))
                        .h_flex()
                        .t_body()
                        .items_center()
                        .child(div().flex_1().min_w_0().truncate().child(t("canvas.groups.ungrouped")))
                        .child(div().t_small().text_color(p.tertiary).child(count.to_string()))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                this.show_group_actions("ungrouped", event.position, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_ungrouped(cx))),
                )
                .child(
                    tool(
                        "solo-ungrouped",
                        "zoom-focus",
                        if solo { "canvas.groups.showEverything" } else { "canvas.groups.onlyUngrouped" },
                        solo,
                        p,
                    )
                    .w(px(26.))
                    .on_click(cx.listener(|this, _, _, cx| this.solo_group("ungrouped", cx))),
                ),
        )
    }
}

fn member_label(body: &Value, adding: bool) -> (&'static str, String) {
    if adding {
        let count = array(&body["members"]).len() - array(&body["expect"]).len();
        ("plus", t_with("canvas.menu.addSelected", &[("count", count.to_string())]))
    } else {
        ("minus", t("canvas.menu.removeSelected"))
    }
}
