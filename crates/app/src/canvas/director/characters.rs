//! 人形的角色图绑定到具体结果。仅在原结果不可用时回退到节点当前选择

use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct Picture {
    pub node: String,
    pub index: usize,
    id: String,
    path: String,
}

impl Picture {
    fn at(node: &Value, index: usize) -> Option<Self> {
        if media(node) != "image" {
            return None;
        }
        let out =
            if node["kind"] == "asset" { (index == 0).then(|| output(node))? } else { array(&node["generation"]["outputs"]).get(index)? };
        if !layout::output_ready(out) || matches!(out["kind"].as_str(), Some("audio" | "video")) {
            return None;
        }
        let path = out["image"].as_str().or_else(|| out["file"].as_str())?.to_owned();
        Some(Self { node: key(node).into(), index, id: out["id"].as_str()?.to_owned(), path })
    }

    fn chosen(node: &Value) -> Option<Self> {
        Self::at(node, layout::output_index(node))
    }

    pub(super) fn bound(item: &Value, nodes: &[Value]) -> Option<Self> {
        let source = &item["source"];
        let id = source["node"].as_str()?;
        let node = nodes.iter().find(|node| key(node) == id)?;
        let wanted = source["index"].as_u64().unwrap_or_default() as usize;
        Self::at(node, wanted).or_else(|| Self::chosen(node))
    }
}

pub(super) fn cast(scene: &Value, nodes: &[Value]) -> Vec<Picture> {
    array(&scene["items"]).iter().filter_map(|item| Picture::bound(item, nodes)).collect()
}

use crate::ui::popup::{self, Align, BoundsCell, Place, Side};
use crate::ui::wash::Wash as _;

#[derive(Clone)]
pub(super) struct Picker {
    figure: Value,
    source: Value,
    bounds: Bounds<Pixels>,
}

impl Picker {
    fn new(item: &Value, bounds: Bounds<Pixels>) -> Self {
        Self { figure: item["id"].clone(), source: item["source"].clone(), bounds }
    }

    fn current(&self, studio: &Studio) -> Option<usize> {
        let index = studio.item?;
        let item = &studio.scene["items"][index];
        (item["kind"] == "figure" && item["id"] == self.figure && item["source"] == self.source).then_some(index)
    }
}

impl Canvas {
    pub(super) fn prepare_character(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        if self.read_only || d.picking.as_ref().is_some_and(|picker| picker.current(d).is_none()) {
            d.picking = None;
        }
        let Some(index) = d.item else { return };
        if let Some(pic) = Picture::bound(&d.scene["items"][index], &self.nodes)
            && self.store.read(cx).images.get(&pic.path).is_none()
            && self.playback_input(&pic.path, cx).is_some()
        {
            self.store.update(cx, |store, cx| store.ensure_images(vec![pic.path], cx));
        }
    }

    fn choose_character(&mut self, picker: &Picker, image: Option<&Picture>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some(d) = &mut self.director else { return };
        d.picking = None;
        cx.notify();
        if self.read_only {
            return;
        }
        let index = picker.current(d);
        let Some(index) = index.filter(|_| image.is_none_or(|pic| self.node(&pic.node).and_then(Picture::chosen).as_ref() == Some(pic)))
        else {
            return toast::error(cx, t("canvas.history.changed"));
        };
        self.edit_scene(cx, |d| {
            let item = &mut d.scene["items"][index];
            if let Some(pic) = image {
                item["source"] = json!({"node":pic.node,"index":pic.index});
            } else if let Some(obj) = item.as_object_mut() {
                obj.remove("source");
            }
        });
    }

    fn character_thumb(&self, pic: Option<&Picture>, size: f32, p: Palette, cx: &App) -> Div {
        let image = pic.and_then(|pic| self.store.read(cx).image(&pic.path));
        let tile = div().flex().items_center().justify_center().size(px(size)).flex_none().rounded(px(8.)).bg(p.alpha1).overflow_hidden();
        if let Some(image) = image {
            tile.child(img(image).size_full().object_fit(ObjectFit::Cover))
        } else {
            tile.child(icon("type-image", 18, p.secondary))
        }
    }

    pub(super) fn character_picker(&self, item: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let bound = Picture::bound(item, &self.nodes).filter(|pic| self.playback_input(&pic.path, cx).is_some());
        let linked = !item["source"].is_null();
        let name = bound
            .as_ref()
            .and_then(|pic| self.node(&pic.node))
            .map(edit::title)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| if linked { t("canvas.run.removedNode") } else { title("chooseImage") });
        let bounds = BoundsCell::default();
        let picker = Picker::new(item, Bounds::default());
        let trigger = div()
            .id("director-character")
            .relative()
            .child(bounds.track())
            .h_flex()
            .flex_1()
            .min_w_0()
            .bg(p.alpha1)
            .rounded(px(12.))
            .p(px(6.))
            .gap(px(8.))
            .items_center()
            .t_small()
            .text_color(p.secondary)
            .when(!self.read_only, |d| d.wash(p.surface_hover))
            .child(self.character_thumb(bound.as_ref(), 36., p, cx))
            .child(div().truncate().flex_1().child(name))
            .when(!self.read_only, |d| {
                let opening = picker.clone();
                d.cursor_pointer().role(Role::Button).aria_label(title(if linked { "changeImage" } else { "chooseImage" })).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if !this.read_only
                            && let Some(d) = &mut this.director
                            && opening.current(d).is_some()
                        {
                            let mut next = opening.clone();
                            next.bounds = bounds.get();
                            d.picking = Some(next);
                            cx.notify();
                        }
                    }),
                )
            });
        div().h_flex().gap(px(6.)).items_center().flex_none().child(trigger).when(linked && !self.read_only, |row| {
            row.child(tool("director-unlink", "close", "canvas.projects.unlink", false, p).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.choose_character(&picker, None, window, cx);
                },
            )))
        })
    }

    pub(super) fn character_popup(&self, window: &mut Window, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.director.as_ref()?;
        let picker = d.picking.as_ref()?;
        let selected = Picture::bound(&d.scene["items"][picker.current(d)?], &self.nodes);
        let mut tiles = div().h_flex().flex_wrap().gap(px(6.)).flex_none();
        let mut empty = true;
        for node in &self.nodes {
            let Some(pic) = Picture::chosen(node).filter(|pic| self.playback_input(&pic.path, cx).is_some()) else { continue };
            let name = edit::title(node);
            let picker = picker.clone();
            let chosen = selected.as_ref() == Some(&pic);
            empty = false;
            tiles = tiles.child(
                div()
                    .id(SharedString::from(format!("director-pic-{}", pic.node)))
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .tooltip(ui::tooltip::text(name))
                    .rounded(px(10.))
                    .p(px(2.))
                    .flex_none()
                    .when(chosen, |tile| tile.bg(p.accent))
                    .when(!chosen, |tile| tile.wash(p.surface_pressed))
                    .child(self.character_thumb(Some(&pic), 56., p, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.choose_character(&picker, Some(&pic), window, cx))),
            );
        }
        let body = div()
            .id("director-character-grid")
            .v_flex()
            .p(px(12.))
            .gap(px(8.))
            .w(px(282.))
            .max_h(px(320.).min(window.viewport_size().height - px(32.)))
            .overflow_y_scroll()
            .bg(p.surface)
            .rounded(px(16.))
            .shadow(p.popover())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().t_caption().text_color(p.secondary).child(title("chooseImage")))
            .when(empty, |body| body.child(div().t_small().py(px(16.)).text_center().text_color(p.secondary).child(title("noImages"))))
            .child(tiles);
        let this = cx.weak_entity();
        Some(popup::popup(window, cx, picker.bounds, Place::new(Side::Right, Align::Start, 12.), body, move |window, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = &mut this.director {
                    d.picking = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            });
        }))
    }
}
