//! 编组、画框、模板的名称与成员管理

pub(super) mod frames;
pub(super) mod groups;
pub(super) mod templates;

use super::surface::tool;
use super::*;

// 画框标签和成员操作共用最后一次拖动的归属，空字符串表示已经移出
pub(super) fn member_frame<'a>(node: &'a Value, pending: &HashMap<&str, &'a str>) -> Option<&'a str> {
    pending.get(key(node)).copied().or_else(|| node["frame"].as_str()).filter(|id| !id.is_empty())
}

#[derive(Default)]
pub(super) struct Manage {
    pub(super) list: panels::List,
    pub(super) templates: templates::Templates,
    pub(super) frame: String,
    pub(super) cover: sync::Coverage,
    created_frame: Option<String>,
    pub(super) group: Option<groups::Menu>,
    pub(super) created: Option<String>,
    pub(super) groups_open: Option<bool>,
    pub(super) group_bounds: crate::ui::popup::BoundsCell,
    pub(super) group_scroll: ScrollHandle,
    pub(super) solo: Option<String>,
    pub(super) hide_ungrouped: bool,
    pub(super) rename: Option<(Panel, String, Entity<InputState>)>,
    rename_original: String,
}

fn item_name<'a>(panel: Panel, id: &str, groups: &'a [Value], frames: &'a [Value]) -> Option<&'a str> {
    let (items, field) = match panel {
        Panel::Groups => (groups, "name"),
        Panel::Frame => (frames, "title"),
        _ => return None,
    };
    items.iter().find(|item| key(item) == id).map(|item| item[field].as_str().unwrap_or_default())
}

impl Canvas {
    pub(super) fn frame_at(&self, r: Rect) -> Option<&str> {
        let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        self.frames.iter().rev().find_map(|frame| {
            if frame["locked"] == true || frame["collapsed"] == true {
                return None;
            }
            let bounds = self.frame_boxes.get(key(frame))?;
            (x > bounds.x && x < bounds.x + bounds.w && y > bounds.y && y < bounds.y + bounds.h).then(|| key(frame))
        })
    }

    pub(super) fn visible_nodes(&self) -> Vec<&Value> {
        layout::visible(&self.nodes, &self.groups, &self.frames, self.manage.solo.as_deref(), self.manage.hide_ungrouped)
    }

    pub(super) fn keep_rename(&mut self, panel: Panel, id: String, value: String, cx: &mut Context<Self>) {
        self.guest_notes.names.insert((panel, id), value);
        toast::error(cx, t("canvas.history.renameConflict"));
    }

    // 画框或编组消失、编辑权限变更时，保留输入框中尚未提交的名称
    pub(super) fn retain_rename(&mut self, content: Option<&Content>, cx: &App) {
        if let Some((panel, id, input)) = &self.manage.rename
            && let Some(current) = item_name(*panel, id, &self.groups, &self.frames)
            && content.is_none_or(|data| item_name(*panel, id, &data.groups, &data.frames).is_none())
        {
            let value = input.read(cx).value().trim().to_owned();
            if !value.is_empty() && value != current && value != self.manage.rename_original {
                self.guest_notes.names.insert((*panel, id.clone()), value);
            }
        }
        if let Some(data) = content {
            self.guest_notes.names.retain(|(panel, id), name| item_name(*panel, id, &data.groups, &data.frames) != Some(name.as_str()));
            if !self.guest_notes.any() {
                self.guest_notes.open = false;
            }
        }
    }

    /// 画框、编组或模板的名称已改动但尚未提交
    #[cfg(target_os = "macos")]
    pub(super) fn renaming_item(&self, cx: &App) -> bool {
        self.manage.rename.as_ref().is_some_and(|(_, _, input)| input.read(cx).value().trim() != self.manage.rename_original)
    }

    fn start_rename(&mut self, panel: Panel, id: String, old: String, window: &mut Window, cx: &mut Context<Self>) {
        self.retain_rename(None, cx);
        let limit = if panel == Panel::Groups { 40 } else { 60 };
        let target = (panel, id.clone());
        let restored = self.guest_notes.names.get(&target).cloned();
        let initial = restored.clone().unwrap_or_else(|| old.clone());
        let input =
            cx.new(|cx| InputState::new(window, cx).default_value(initial).validate(move |value, _| value.chars().count() <= limit));
        self.manage.rename_original.clone_from(&old);
        self.manage.rename = Some((panel, id.clone(), input.clone()));
        cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
            if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                || !this.manage.rename.as_ref().is_some_and(|(_, _, editor)| editor == input)
            {
                return;
            }
            this.manage.rename = None;
            let submit = matches!(event, InputEvent::PressEnter { .. });
            if submit {
                this.focus.focus(window, cx);
            }
            cx.notify();
            let value = input.read(cx).value().trim().to_owned();
            let latest = item_name(panel, &id, &this.groups, &this.frames);
            if matches!(panel, Panel::Groups | Panel::Frame) && latest.is_none() {
                return;
            }
            this.guest_notes.names.remove(&target);
            this.guest_notes.open &= this.guest_notes.any();
            if (value.is_empty() && panel != Panel::Frame) || value == old || this.read_only {
                return;
            }
            if let Some(latest) = latest {
                if latest == value {
                    return;
                }
                if latest != old {
                    return this.keep_rename(panel, id.clone(), value, cx);
                }
            }
            if !submit && restored.is_some() {
                this.guest_notes.names.insert(target.clone(), value);
                return;
            }
            match panel {
                Panel::Groups => this.send(Method::PATCH, format!("/api/canvas/groups/{id}"), json!({"name":value,"expectName":old}), cx),
                Panel::Templates if this.owner() => {
                    this.send(Method::PATCH, format!("/api/canvas/templates/{id}"), json!({"name":value,"expectName":old}), cx)
                }
                Panel::Frame => this.change(json!({"frames":[{"key":id,"title":value,"expect":{"title":old}}]}), cx),
                _ => {}
            }
        })
        .detach();
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        cx.notify();
    }

    fn rename_field(&self, panel: Panel, id: &str, window: &Window, cx: &App) -> Option<AnyElement> {
        self.manage
            .rename
            .as_ref()
            .filter(|(p, key, _)| *p == panel && key == id)
            .map(|(_, _, editor)| ui::field::input(editor, window, cx).into_any_element())
    }

    pub(super) fn frame_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let id = self.manage.frame.clone();
        let mut body = div().v_flex().gap(px(8.)).p(px(8.)).flex_none();
        let Some(frame) = self.frames.iter().find(|frame| key(frame) == id) else { return body };
        let name = frame["title"].as_str().unwrap_or_default().to_owned();
        if let Some(editor) = self.rename_field(Panel::Frame, &id, window, cx) {
            body = body.child(editor);
        } else {
            body = body.child(button::outline("rename-frame", t("canvas.frames.rename")).small().icon("edit").on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| this.start_rename(Panel::Frame, id.clone(), name.clone(), window, cx)
            })));
        }
        let old = frame["color"].as_u64().unwrap_or_default() as usize;
        let mut colors = div().h_flex().gap(px(8.)).items_center().justify_between();
        for i in 0..7 {
            let body = json!({"frames":[{"key":id,"color":i,"expect":{"color":old}}]});
            colors = colors.child(
                div()
                    .id(("frame-color", i))
                    .size(px(25.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded_full()
                    .bg(live::group_color(i, p))
                    .cursor_pointer()
                    .when(i == old, |d| d.child(icon("check", 16, p.on_image)))
                    .tooltip(ui::tooltip::text(t(&format!("canvas.frames.colors.{i}"))))
                    .on_click(cx.listener(move |this, _, _, cx| this.change(body.clone(), cx))),
            );
        }
        body = body.child(colors);
        let membership = self.pending_membership();
        let items = self.nodes.iter().filter(|n| member_frame(n, &membership) == Some(id.as_str()));
        let ids: Vec<_> = items.clone().filter(|n| n["kind"] == "draft" && n["bypass"] != true).map(|n| key(n).to_owned()).collect();
        if self.owner() && !ids.is_empty() {
            body = body.child(
                button::outline("run-frame", t_with("canvas.menu.generateFrame", &[("count", ids.len().to_string())]))
                    .icon("play")
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| this.plan_nodes(ids.clone(), cx))),
            );
        }
        if self.owner() {
            let count = self.clips_for(Some(&id)).len();
            body = body.child(
                button::outline("cut-frame", crate::canvas::cut::label(count, cx))
                    .small()
                    .icon("agent-editing")
                    .disabled(count == 0)
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, window, cx| {
                            let clips = this.clips_for(Some(&id));
                            if !clips.is_empty() {
                                this.open_cut(Some(clips), window, cx)
                            }
                        }
                    })),
            );
        }
        if items.clone().next().is_some() {
            body = body.child(button::outline("copy-frame", t("canvas.menu.copy")).small().icon("copy").on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| this.copy_pieces(Some(&id), cx)
            })));
            if self.owner() && items.clone().any(|n| matches!(n["kind"].as_str(), Some("draft" | "generation" | "script" | "text"))) {
                body = body.child(button::outline("template-frame", t("canvas.menu.saveTemplate")).small().icon("cube").on_click(
                    cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| this.save_template(Some(&id), cx)
                    }),
                ));
            }
        }
        let all: Vec<_> = items.clone().map(|n| key(n).to_owned()).collect();
        if self.can_download(&all) {
            body = body.child(
                button::outline("download-frame", t("canvas.frames.download"))
                    .small()
                    .icon("download")
                    .on_click(cx.listener(move |this, _, _, cx| this.download_nodes(&all, cx))),
            );
        }
        let shown: Vec<_> = items.filter(|n| self.boxes.contains_key(key(n))).map(|n| key(n).to_owned()).collect();
        if !shown.is_empty() {
            if !self.auto && frame["locked"] != true {
                body = body.child(button::outline("tidy-frame", t("canvas.frames.tidy")).small().icon("tidy").on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| this.tidy_frame(&id, cx)
                })));
            }
            body = body.child(
                button::outline("select-frame", t_with("canvas.menu.selectMembers", &[("count", shown.len().to_string())]))
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| this.select(shown.clone(), cx))),
            );
        }
        let mut toggles = div().h_flex().gap(px(8.));
        for (field, off, on) in
            [("collapsed", "canvas.frames.collapse", "canvas.frames.expand"), ("locked", "canvas.frames.lock", "canvas.frames.unlock")]
        {
            let enabled = frame[field] == true;
            let edit = json!({"frames":[{"key":id,(field):!enabled,"expect":{(field):enabled}}]});
            toggles = toggles.child(
                div().flex_1().child(
                    button::outline(field, t(if enabled { on } else { off }))
                        .small()
                        .fill()
                        .on_click(cx.listener(move |this, _, _, cx| this.change(edit.clone(), cx))),
                ),
            );
        }
        body.child(toggles).child(button::outline("remove-frame", t("canvas.frames.remove")).small().icon("close").on_click(cx.listener(
            move |this, _, _, cx| {
                this.panel = None;
                this.anchor = None;
                this.remove_frame(&id, cx);
            },
        )))
    }
}
