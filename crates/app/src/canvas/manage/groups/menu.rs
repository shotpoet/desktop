//! 选中节点加入指定编组、移出某个编组，以及未编组节点的临时筛选

use super::*;
use crate::ui::wash::Wash as _;

pub(in crate::canvas) enum Menu {
    One(Value),
    Add(Vec<String>),
    Ungrouped,
}

fn name_row(group: &Value, text: String, p: Palette) -> Stateful<Div> {
    let color = live::group_color(group["color"].as_u64().unwrap_or_default() as usize, p);
    div()
        .id(SharedString::from(format!("pick-group-{}", key(group))))
        .h_flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(36.))
        .px(px(12.))
        .rounded(px(8.))
        .cursor_pointer()
        .wash(p.surface_hover)
        .tooltip(ui::tooltip::text(text.clone()))
        .child(div().size(px(9.)).flex_none().rounded_full().bg(color))
        .child(div().t_body().flex_1().min_w_0().truncate().child(text))
}

impl Canvas {
    pub(in crate::canvas) fn group_menu_title(&self) -> String {
        match self.manage.group.as_ref() {
            Some(Menu::One(g)) => g["name"].as_str().unwrap_or_default().to_owned(),
            Some(Menu::Add(_)) => t("canvas.menu.addToGroupTitle"),
            Some(Menu::Ungrouped) => t("canvas.groups.ungrouped"),
            None => String::new(),
        }
    }

    pub(super) fn group_menu_valid(&self) -> bool {
        match self.manage.group.as_ref() {
            Some(Menu::One(g)) => self.groups.contains(g),
            Some(Menu::Add(selection)) => !self.read_only && self.selected == *selection && !self.group_selection().is_empty(),
            Some(Menu::Ungrouped) => true,
            None => false,
        }
    }

    fn member_row(&self, group: &Value, body: Value, adding: bool, cx: &Context<Self>) -> Stateful<Div> {
        let name = group["name"].as_str().unwrap_or_default().to_owned();
        let label = if adding { name } else { t_with("canvas.menu.removeFrom", &[("name", name)]) };
        let group = group.clone();
        let selected = self.selected.clone();
        name_row(&group, label, cx.theme()).on_click(cx.listener(move |this, _, _, cx| {
            this.panel = None;
            if this.selected != selected {
                return toast::error(cx, t("canvas.history.changed"));
            }
            this.change_group(&group, &body, cx);
        }))
    }

    pub(in crate::canvas) fn group_selection_menu(&self, mut body: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let members = self.group_selection();
        if self.read_only || members.is_empty() {
            return body;
        }
        body = body
            .child(
                row("canvas.menu.group", "group", t("canvas.menu.group"), p).on_click(cx.listener(|this, _, _, cx| this.group(false, cx))),
            )
            .child(row("canvas.menu.addToGroup", "plus", t("canvas.menu.addToGroup"), p).on_click(cx.listener(|this, _, _, cx| {
                this.manage.group = Some(Menu::Add(this.selected.clone()));
                this.panel = Some(Panel::Group);
                cx.notify();
            })));
        if self.selected.len() == 1 {
            for group in &self.groups {
                if let Some(change) = changed_members(group, &members, false) {
                    body = body.child(self.member_row(group, change, false, cx));
                }
            }
        } else if self.groups.iter().any(|g| array(&g["members"]).iter().any(|m| members.iter().any(|id| m == *id))) {
            body = body.child(row("canvas.menu.removeFromGroups", "minus", t("canvasGroups.removeAll"), p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.panel = None;
                    this.group(true, cx);
                },
            )));
        }
        body
    }

    pub(super) fn group_picker(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let members = self.group_selection();
        let mut list = div().v_flex().flex_none().gap(px(2.));
        for group in &self.groups {
            if let Some(change) = changed_members(group, &members, true) {
                list = list.child(self.member_row(group, change, true, cx));
            }
        }
        list.child(row("new-from-selection", "plus", t("canvas.menu.newGroup"), p).on_click(cx.listener(|this, _, _, cx| {
            if this.group_menu_valid() {
                let members = this.group_selection().into_iter().map(str::to_owned).collect();
                this.select(members, cx);
                this.group(false, cx);
            }
        })))
    }

    /// 编组计数包含筛选隐藏和折叠画框中的成员，排除已删除的素材与结果
    pub(super) fn group_members(&self) -> (HashSet<&str>, Vec<String>) {
        let grouped: HashSet<_> = self.groups.iter().flat_map(|g| array(&g["members"])).filter_map(Value::as_str).collect();
        let mut members = HashSet::new();
        let mut loose = Vec::new();
        for node in layout::visible(&self.nodes, &[], &[], None, false) {
            if grouped.contains(key(node)) {
                members.insert(key(node));
            } else if node["kind"] != "draft" {
                loose.push(key(node).to_owned());
            }
        }
        (members, loose)
    }

    pub(super) fn toggle_ungrouped(&mut self, cx: &mut Context<Self>) {
        self.manage.hide_ungrouped = self.manage.solo.as_deref().map_or(!self.manage.hide_ungrouped, |id| id == "ungrouped");
        self.manage.solo = None;
        self.relayout();
        cx.notify();
    }
}
