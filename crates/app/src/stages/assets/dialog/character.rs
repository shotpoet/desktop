//! 从当前角色的选中版本追加造型或新建角色

use super::*;
use crate::{images::Thumb, ui::button};

pub(super) struct Form {
    picture: Picture,
    name: Entity<InputState>,
    description: Entity<TextareaState>,
}

impl Form {
    pub(super) fn is_composing(&self, cx: &App) -> bool {
        self.name.read(cx).is_composing() || self.description.read(cx).is_composing()
    }
}

impl AssetDialog {
    pub(super) fn choose_character(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picture) = self.picture.take() else { return };
        let Some(asset) = self.asset(cx) else { return };
        cx.notify();
        if let Some(key) = key {
            self.store.update(cx, |store, cx| store.save_character_picture(picture, Destination::Existing(key), cx, |_| {}));
            return;
        }

        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(asset.name)
                .placeholder(t("canvasLibrary.name"))
                .validate(|text, _| text.chars().count() <= 80)
        });
        let description = cx.new(|cx| {
            TextareaState::new(window, cx).default_value(asset.description).placeholder(t("canvasLibrary.descriptionPlaceholder"))
        });
        cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        cx.subscribe(&description, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        name.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.character = Some(Form { picture, name, description });
    }

    pub(super) fn cancel_character(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).assets.characters.saving {
            return;
        }
        self.character = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn create_character(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.character.as_ref() else { return };
        if form.is_composing(cx) {
            return;
        }
        let picture = form.picture.clone();
        let destination =
            Destination::New { name: form.name.read(cx).value().to_string(), description: form.description.read(cx).value().to_string() };
        let dialog = cx.entity().downgrade();
        self.store.update(cx, |store, cx| {
            store.save_character_picture(picture, destination, cx, move |cx| {
                let _ = dialog.update(cx, |this, cx| {
                    this.character = None;
                    this.focused = false;
                    cx.notify();
                });
            })
        });
    }

    pub(super) fn character_form(&self, p: Palette, form: &Form, cx: &Context<Self>) -> AnyElement {
        let source = self.store.read(cx);
        let saving = source.assets.characters.saving;
        let count = form.description.read(cx).value().chars().count();
        let valid = !form.name.read(cx).value().trim().is_empty() && count <= 2000;
        let preview = form.picture.preview.as_ref().and_then(|key| source.images.get(key));
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("project-character-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(p.overlay_image)
                    .occlude()
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_character(window, cx))),
            )
            .child(
                div()
                    .relative()
                    .v_flex()
                    .w(px(420.))
                    .p(px(24.))
                    .gap(px(12.))
                    .rounded(px(20.))
                    .bg(p.surface)
                    .shadow(p.dialog())
                    .occlude()
                    .child(div().t_title().text_color(p.primary).child(t("canvasLibrary.new")))
                    .when_some(source.account.workspace.as_ref(), |card, team| {
                        card.child(
                            div()
                                .t_caption()
                                .text_color(p.tertiary)
                                .child(t_with("canvasLibrary.teamShared", &[("team", team.name.clone())])),
                        )
                    })
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .size(px(72.))
                                    .flex_none()
                                    .overflow_hidden()
                                    .rounded(px(12.))
                                    .bg(p.surface_hover)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(match preview {
                                        Some(Thumb::Ready(data)) => {
                                            img(ImageSource::Image(data)).size_full().object_fit(ObjectFit::Cover).into_any_element()
                                        }
                                        _ => icon("asset-character", 20, p.secondary).into_any_element(),
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .v_flex()
                                    .gap_1()
                                    .child(div().t_caption().text_color(p.secondary).child(t("canvasLibrary.name")))
                                    .child(Input::new(&form.name).disabled(saving)),
                            ),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .child(div().t_caption().text_color(p.secondary).child(t("canvasLibrary.description")))
                            .child(Textarea::new(&form.description).h(px(92.)).disabled(saving))
                            .when(count > 2000, |area| area.child(div().t_caption().text_color(p.warning).child(format!("{count}/2000")))),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .when(saving, |footer| footer.child(ring_spinner(p, 16., 1.)))
                            .child(
                                button::outline("cancel-character", t("common.cancel"))
                                    .disabled(saving)
                                    .on_click(cx.listener(|this, _, window, cx| this.cancel_character(window, cx))),
                            )
                            .child(
                                button::primary("create-character", t("common.save"))
                                    .disabled(saving || !valid)
                                    .on_click(cx.listener(|this, _, _, cx| this.create_character(cx))),
                            ),
                    ),
            )
            .into_any_element()
    }
}
