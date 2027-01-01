//! 资产的卡片与菜单：历史记录为方图，其余为资产票

use super::*;
use crate::images::Thumb;
use crate::pages::cards::folder_entry;
use crate::pages::widgets::date_stamp;
use crate::theme::{ThemeExt, Typography};
use crate::ui::dialog::{Confirm, confirm};
use crate::ui::menu::{Entry, Item, MenuEvent, show};
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::popup::{Align, Place, Side};
use crate::ui::stub::{Cover, Stub};
use crate::ui::{icon, tooltip};
use gpui_kit::prelude::FluentBuilder as _;

fn kind_label(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "desktop.assets.image",
        MediaKind::Video => "desktop.assets.video",
        MediaKind::Audio => "desktop.assets.audio",
    }
}

fn kind_glyph(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "picture",
        MediaKind::Video => "film",
        MediaKind::Audio => "music",
    }
}

impl AssetLibrary {
    fn close_preview(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.preview = None;
        cx.notify();
    }

    pub(super) fn show_menu(&mut self, key: String, entries: Vec<Entry>, cx: &mut Context<Self>) {
        if self.menu.take().is_some_and(|(open, _)| open == key) {
            return cx.notify();
        }
        let view = cx.new(|_| MenuView::new(entries, 220.));
        cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((key, view));
        cx.notify();
    }

    pub(super) fn overlay(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, view) = self.menu.as_ref().filter(|(open, _)| open == key)?;
        let page = cx.weak_entity();

        Some(show(window, cx, view, self.cells.get(key).get(), Place::new(Side::Below, Align::End, 4.), move |_, cx| {
            let _ = page.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        }))
    }

    /// 菜单项「标签」：固定分类、已有标签与新建
    fn tag_entry(&self, asset: &Asset, cx: &mut Context<Self>) -> Entry {
        let item = |label: String, checked: bool, glyph: &'static str| {
            let (store, id, name) = (self.store.clone(), asset.id.clone(), label.clone());

            Entry::Item(
                Item::new(label, move |_, cx| store.update(cx, |store, cx| store.tag_asset(name.clone(), Some(id.clone()), checked, cx)))
                    .icon(glyph)
                    .checked(checked),
            )
        };
        let library = &self.store.read(cx).library;
        let mut entries = CATEGORIES
            .iter()
            .enumerate()
            .map(|(index, (tint, label, _))| {
                // 已有同一分类的合集时沿用它的名称
                let name = library.collections.iter().find(|item| category(&item.name) == Some(index)).map(|item| item.name.clone());

                item(name.unwrap_or_else(|| t(label)), asset.categories.contains(&index), tint.glyph())
            })
            .collect::<Vec<_>>();
        let tags = self.tags(cx);
        if !tags.is_empty() {
            entries.push(Entry::Separator);
            entries.extend(tags.into_iter().map(|(_, name)| {
                let checked = asset.tags.contains(&name);

                item(name, checked, "bookmark")
            }));
        }
        let (page, id) = (cx.weak_entity(), asset.id.clone());
        entries.push(Entry::Separator);
        entries.push(Entry::Item(
            Item::new(t("desktop.assets.newTag"), move |window, cx| {
                let _ = page.update(cx, |this, cx| this.name_tag(None, "", Some(id.clone()), window, cx));
            })
            .icon("plus"),
        ));

        Entry::Submenu { icon: Some("bookmark"), label: t("desktop.assets.tags").into(), trail: None, width: 200., entries }
    }

    fn options(&mut self, asset: &Asset, cx: &mut Context<Self>) {
        let (page, shown) = (cx.weak_entity(), asset.clone());
        let mut entries = vec![Entry::Item(
            Item::new(t("desktop.assets.view"), move |_, cx| {
                let _ = page.update(cx, |this, cx| {
                    this.preview = Some(shown.clone());
                    cx.notify();
                });
            })
            .icon("eye"),
        )];
        let (store, id, on) = (self.store.clone(), asset.id.clone(), !asset.favorite);
        entries.push(Entry::Item(
            Item::new(t(if on { "desktop.assets.favorite" } else { "desktop.assets.unfavorite" }), move |_, cx| {
                store.update(cx, |store, cx| store.favorite_asset(id.clone(), on, cx))
            })
            .icon(if on { "card-like" } else { "card-like-solid" }),
        ));
        entries.push(self.tag_entry(asset, cx));
        if self.tab != Tab::History {
            entries.push(folder_entry(&self.store, self.tab.space(), &asset.item(), cx));
        }
        if asset.file.is_some() || asset.image.is_some() {
            let (page, saved) = (cx.weak_entity(), asset.clone());
            entries.push(Entry::Item(
                Item::new(t("desktop.assets.saveAs"), move |_, cx| {
                    let _ = page.update(cx, |this, cx| this.save_as(&saved, cx));
                })
                .icon("download"),
            ));
        }
        let (store, id, name) = (self.store.clone(), asset.id.clone(), asset.name.clone());
        entries.push(Entry::Separator);
        entries.push(Entry::Item(
            Item::new(t("common.delete"), move |_, cx| {
                let (store, id) = (store.clone(), id.clone());
                confirm(
                    cx,
                    Confirm {
                        title: t("desktop.assets.delete").into(),
                        text: crate::i18n::t_with("desktop.assets.deleteText", &[("name", name.clone())]).into(),
                        ok: t("common.delete").into(),
                        danger: true,
                        on_ok: std::rc::Rc::new(move |_, cx| store.update(cx, |store, cx| store.delete_asset(id.clone(), cx))),
                    },
                );
            })
            .icon("delete"),
        ));
        self.show_menu(asset.id.clone(), entries, cx);
    }

    /// 历史记录里的方图
    pub(super) fn tile(&self, asset: &Asset, side: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let id = SharedString::from(format!("asset-{}", asset.id));
        let hovered = window.use_keyed_state(SharedString::from(format!("{id}-hover")), cx, |_, _| false);
        let open = self.menu.as_ref().is_some_and(|(key, _)| *key == asset.id);
        let over = *hovered.read(cx) || open;
        let lift = element_tween(window, cx, SharedString::from(format!("{id}-lift")), if over { 1. } else { 0. }, 320, cubic_out);
        let image = asset.image.as_deref().and_then(|path| match self.store.read(cx).images.get(path) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        });
        let grow = side * 0.04 * lift;
        let (shown, owned) = (asset.clone(), asset.clone());
        let context = asset.clone();

        div()
            .id(id)
            .relative()
            .size(px(side))
            .flex_none()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(p.surface_hover)
            .cursor_pointer()
            .map(|tile| match image {
                Some(image) => tile.child(
                    img(ImageSource::Image(image))
                        .absolute()
                        .left(px(-grow / 2.))
                        .top(px(-grow / 2.))
                        .size(px(side + grow))
                        .rounded(px(12. + grow / 2.))
                        .object_fit(ObjectFit::Cover),
                ),
                None => tile.flex().items_center().justify_center().child(icon(kind_glyph(asset.kind), 28, p.tertiary)),
            })
            .when(asset.kind != MediaKind::Image, |tile| {
                tile.child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .bottom(px(8.))
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .bg(p.shade())
                        .child(icon(if asset.kind == MediaKind::Video { "play" } else { "music" }, 14, rgb(0xFFFFFF))),
                )
            })
            .child(
                div()
                    .id("options")
                    .absolute()
                    .right(px(8.))
                    .top(px(8.))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(p.shade())
                    .opacity(lift)
                    .child(self.cells.get(&asset.id).track())
                    .child(icon("more-dots", 16, rgb(0xFFFFFF)))
                    .when(!open, |button| button.tooltip(tooltip::text(t("desktop.assets.options"))))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.options(&owned, cx);
                    }))
                    .children(self.overlay(&asset.id, window, cx)),
            )
            .on_hover(move |over, _, cx| {
                hovered.update(cx, |state, cx| {
                    *state = *over;
                    cx.notify();
                })
            })
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| this.options(&context, cx)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.preview = Some(shown.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn stub(&self, asset: &Asset, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (tint, label) = match (asset.categories.first(), asset.tags.first()) {
            (Some(index), _) => (CATEGORIES[*index].0, t(CATEGORIES[*index].1)),
            (None, Some(tag)) => (Tint::Plain, tag.clone()),
            _ => (Tint::Plain, t(kind_label(asset.kind))),
        };
        let image = asset.image.as_deref().and_then(|path| match self.store.read(cx).images.get(path) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        });
        let plain = asset.categories.is_empty() && asset.tags.is_empty();
        let (options, open) = (cx.weak_entity(), cx.weak_entity());
        let (owned, shown) = (asset.clone(), asset.clone());
        let overlay = self.overlay(&asset.id, window, cx);

        Stub::new(format!("stub-{}", asset.id), width, tint, label, asset.name.clone())
            .glyph(if plain { kind_glyph(asset.kind) } else { tint.glyph() })
            .time(date_stamp(asset.at))
            .cover(image.map_or(Cover::Glyph(kind_glyph(asset.kind)), Cover::Image))
            .video(asset.kind == MediaKind::Video)
            .menu(self.cells.get(&asset.id), t("desktop.assets.options"), overlay, move |_, cx| {
                let _ = options.update(cx, |this, cx| this.options(&owned, cx));
            })
            .on_open(move |_, cx| {
                let _ = open.update(cx, |this, cx| {
                    this.preview = Some(shown.clone());
                    cx.notify();
                });
            })
            .into_any_element()
    }

    /// 大图预览：点击空白处或按 Esc 关闭
    pub(super) fn lightbox(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let asset = self.preview.clone()?;
        let p = cx.theme();
        let (w, h) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let (width, height) = ((w - 200.).min(1100.), h - 160.);
        let image = asset.image.as_deref().and_then(|path| match self.store.read(cx).images.get(path) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        });
        let saved = asset.clone();
        let panel = div()
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .overflow_hidden()
            .child(
                div()
                    .h(px(60.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(20.))
                    .pr(px(12.))
                    .child(div().flex_1().min_w_0().truncate().t_body_strong().child(asset.name.clone()))
                    .child(div().t_stamp().text_color(p.secondary).child(date_stamp(asset.at)))
                    .child(crate::ui::tabs::icon_button("asset-save", "download", t("desktop.assets.saveAs"), false, cx, {
                        let page = cx.weak_entity();
                        move |_, cx| {
                            let _ = page.update(cx, |this, cx| this.save_as(&saved, cx));
                        }
                    }))
                    .child(crate::ui::tabs::icon_button("asset-close", "close", t("common.close"), false, cx, {
                        let page = cx.weak_entity();
                        move |window, cx| {
                            let _ = page.update(cx, |_, cx| crate::ui::dialog::leave_in(window, cx, Self::close_preview));
                        }
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(px(12.))
                    .mb(px(12.))
                    .rounded(px(16.))
                    .overflow_hidden()
                    .bg(p.background)
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|stage| match image {
                        Some(image) => stage.child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Contain)),
                        None => stage.child(icon(kind_glyph(asset.kind), 48, p.tertiary)),
                    }),
            );
        let page = cx.weak_entity();

        Some(crate::ui::dialog::modal(window, p, panel, move |window, cx| {
            let _ = page.update(cx, |_, cx| crate::ui::dialog::leave_in(window, cx, Self::close_preview));
        }))
    }
}
