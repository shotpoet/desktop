//! 把画布上选中的图片存为角色造型，写入前核对原件与当前工作区

use super::*;
use crate::canvas::media::Asset;
use crate::ui::wash::Wash as _;

pub(super) struct Picture {
    pub origin: Asset,
    pub name: String,
    pub item: Item,
}

fn included(role: &Value, asset: &str) -> bool {
    array(&role["looks"]).iter().any(|look| look["media"]["file"]["id"] == asset)
}

impl Canvas {
    /// 选中图片可以存入角色库时，返回它的来源
    pub(in crate::canvas::panels) fn look_source(&self, cx: &App) -> Option<Asset> {
        let origin = Asset::selected(self)?;
        let node = self.node(&origin.node)?;
        let usable = self.can_import(cx) && media(node) == "image" && output(node)["kind"] == "image" && preview(node).is_some();
        usable.then_some(origin)
    }

    pub(in crate::canvas::panels) fn save_look_action(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let origin = self.look_source(cx).filter(|origin| origin.node == key(node))?;
        Some(
            row("save-character-look", "asset-character", t("canvasLibrary.saveLook"), p)
                .on_click(cx.listener(move |this, _, window, cx| this.open_look(&origin, window, cx))),
        )
    }

    pub(in crate::canvas::panels) fn open_look(&mut self, origin: &Asset, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.saving() || !matches!(self.panel, Some(Panel::Selection | Panel::Menu)) {
            return;
        }
        if !origin.current(self) {
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        self.library.show_characters = true;
        if self.library.dirty(cx) {
            self.open_panel(Panel::Library, window, cx);
            toast::error(cx, t("canvasLibrary.finishEditing"));
            return;
        }
        let Some(node) = self.node(&origin.node) else { return };
        let Some(item) = Item::from_output(node, output(node), origin.index, false) else { return };
        let name = text(&node["name"]).trim().chars().take(80).collect();
        self.library.editor = None;
        self.open_panel(Panel::Library, window, cx);
        self.clear_search(window, cx);
        if let Some(cover) = item.cover() {
            self.store.update(cx, |store, cx| store.ensure_images(vec![cover], cx));
        }
        self.library.picture = Some(Picture { origin: origin.clone(), item, name });
        cx.notify();
    }

    pub(super) fn look_destination(&self, i: usize, role: &Value, source: &Picture, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let id = key(role).to_owned();
        let name = text(&role["name"]).to_owned();
        let duplicate = included(role, source.item.id());
        let full = array(&role["looks"]).len() >= 20;
        let disabled =
            duplicate || full || self.library.saving() || self.library.loading_characters.is_some() || !source.origin.current(self);
        div()
            .id(("append-character-look", i))
            .h_flex()
            .items_center()
            .h(px(36.))
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(8.))
            .t_body()
            .when(!disabled, |el| el.wash(p.surface_hover))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .when(duplicate, |el| el.child(icon("check", 16, p.accent)))
            .when(!duplicate && full, |el| el.child(div().t_caption().text_color(p.tertiary).child(t("canvasLibrary.full"))))
            .when(!disabled, |el| el.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.append_look(&id, cx))))
    }
}
