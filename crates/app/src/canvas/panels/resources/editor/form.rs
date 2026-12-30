//! 角色编辑器中的字段、造型顺序与配音参数

use super::*;

fn label(key: &str, p: Palette) -> Div {
    div().t_caption().text_color(p.secondary).child(t(key))
}

pub(super) fn input(state: &Entity<InputState>, saving: bool, p: Palette) -> Div {
    div()
        .min_w_0()
        .flex_1()
        .rounded(px(10.))
        .bg(p.background)
        .border_1()
        .border_color(p.border)
        .px(px(4.))
        .t_body()
        .child(Input::new(state).appearance(false).bordered(false).disabled(saving))
}

fn multiline(state: &Entity<TextareaState>, max: usize, saving: bool, p: Palette, cx: &App) -> Div {
    let count = state.read(cx).value().chars().count();
    div()
        .v_flex()
        .rounded(px(10.))
        .bg(p.background)
        .border_1()
        .border_color(p.border)
        .px(px(4.))
        .t_body()
        .child(Textarea::new(state).appearance(false).bordered(false).disabled(saving))
        .when(count > max, |el| el.child(div().t_caption().text_color(p.warning).child(format!("{count}/{max}"))))
}

impl Canvas {
    pub(in crate::canvas::panels::resources) fn character_editor(&self, edit: &Editor, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let saving = self.library.saving();
        let changed = edit.origin.as_ref().is_some_and(|origin| !origin.current(self));
        let mut fields = div()
            .v_flex()
            .gap(px(8.))
            .px(px(4.))
            .pb(px(8.))
            .when(edit.conflict, |el| {
                let id = edit.key.clone();
                let exists = self.library.characters.iter().any(|role| key(role) == id);
                el.child(div().t_caption().text_color(p.warning).child(t("canvasLibrary.conflict"))).child(
                    div()
                        .h_flex()
                        .flex_wrap()
                        .gap(px(5.))
                        .child(button::outline("duplicate-character", t("canvasLibrary.duplicateCharacter")).small().on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(edit) = &mut this.library.editor {
                                    edit.duplicate();
                                }
                                cx.notify();
                            },
                        )))
                        .when(self.library.character_error, |el| {
                            el.child(
                                button::outline("retry-character", t("common.retry"))
                                    .small()
                                    .disabled(self.library.loading_characters.is_some())
                                    .on_click(cx.listener(|this, _, _, cx| this.fetch_characters(cx))),
                            )
                        })
                        .when(exists && !self.library.character_error, |el| {
                            el.child(
                                button::outline("reload-character", t("canvasLibrary.reloadCharacter"))
                                    .small()
                                    .disabled(self.library.loading_characters.is_some())
                                    .on_click(cx.listener(move |this, _, window, cx| this.edit_character(Some(&id), window, cx))),
                            )
                        }),
                )
            })
            .child(label("canvasLibrary.name", p))
            .child(div().h_flex().child(input(&edit.name, saving, p)))
            .child(label("canvasLibrary.description", p))
            .child(multiline(&edit.description, 2000, saving, p, cx))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(label("canvasLibrary.looks", p))
                    .child(div().t_caption().text_color(p.tertiary).child(format!("{}/20", edit.looks.len()))),
            );
        for (i, look) in edit.looks.iter().enumerate() {
            let image = look.file.clone();
            fields = fields.child(
                div()
                    .id(("character-look", i))
                    .h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().id("look-preview").size(px(52.)).flex_none().rounded(px(8.)).overflow_hidden().map(|el| {
                        if let Some(item) = image {
                            el.cursor_pointer()
                                .child(self.resource_cover(&item, p, cx))
                                .on_click(cx.listener(move |this, _, _, cx| this.preview_resource(&item, cx)))
                        } else {
                            el.t_caption().text_color(p.tertiary).child(t("canvasLibrary.lookGone"))
                        }
                    }))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .when(i == 0, |el| el.child(label("canvasLibrary.mainLook", p)))
                            .child(div().h_flex().child(input(&look.name, saving, p))),
                    )
                    .when(!saving && i > 0, |el| {
                        el.child(tool("main-look", "check", "canvasLibrary.setMain", false, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(edit) = &mut this.library.editor
                                    && i < edit.looks.len()
                                {
                                    edit.looks[..=i].rotate_right(1);
                                    edit.scroll.set_offset(point(px(0.), px(0.)));
                                    cx.notify();
                                }
                            },
                        )))
                    })
                    .when(!saving, |el| {
                        el.child(tool("remove-look", "close", "canvasLibrary.removeLook", false, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(edit) = &mut this.library.editor
                                    && i < edit.looks.len()
                                {
                                    let removed = edit.looks.remove(i);
                                    if edit.origin.as_ref().is_some_and(|origin| removed.file.as_ref().is_some_and(|f| f.id() == origin.id))
                                    {
                                        edit.origin = None;
                                    }
                                    cx.notify();
                                }
                            },
                        )))
                    }),
            );
        }
        if edit.looks.len() < 20 {
            fields = fields.child(
                button::outline("choose-look", t("canvasLibrary.addLook"))
                    .icon("plus")
                    .small()
                    .disabled(saving)
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(Pick::Look, window, cx))),
            );
        }
        fields = fields.child(label("canvasLibrary.sample", p));
        if let Some(item) = &edit.sample {
            let preview = item.clone();
            let title = crate::canvas::edit::display_name(&item.output).unwrap_or_else(|| item.id());
            fields = fields.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        tool("sample-preview", "play", "canvasLibrary.preview", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.preview_resource(&preview, cx))),
                    )
                    .child(div().flex_1().min_w_0().truncate().t_body().child(title.to_owned()))
                    .when(!saving, |el| {
                        el.child(tool("remove-sample", "close", "canvasLibrary.removeSample", false, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(edit) = &mut this.library.editor {
                                    edit.sample = None;
                                }
                                cx.notify();
                            },
                        )))
                    }),
            );
        }
        fields = fields.child(
            button::outline("choose-sample", t("canvasLibrary.chooseSample"))
                .small()
                .icon("sound")
                .disabled(saving)
                .on_click(cx.listener(|this, _, window, cx| this.open_picker(Pick::Sample, window, cx))),
        );
        if !self.library.speech.is_empty() || edit.voice.is_object() {
            fields = fields.child(self.voice_fields(edit, p, cx));
        }
        div()
            .v_flex()
            .min_h_0()
            .gap(px(6.))
            .child(div().id("character-fields").track_scroll(&edit.scroll).overflow_y_scroll().min_h_0().child(fields))
            .when(changed, |d| d.child(div().flex_none().t_caption().text_color(p.warning).child(t("canvasLibrary.sourceChanged"))))
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(p.border)
                    .when(edit.existing() && !saving && !edit.conflict, |el| {
                        el.child(
                            tool("remove-character", "delete", "canvasLibrary.delete", false, p)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_character_delete(cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button::outline("cancel-character", t("common.cancel"))
                            .small()
                            .disabled(saving)
                            .on_click(cx.listener(|this, _, window, cx| this.cancel_character(window, cx))),
                    )
                    .child(
                        button::primary("save-character", t("common.save"))
                            .small()
                            .disabled(saving || changed || !edit.valid(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.save_character(false, cx))),
                    ),
            )
    }

    fn cancel_character(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.saving() {
            return;
        }
        if !self.library.dirty(cx) {
            self.library.editor = None;
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let target = cx.weak_entity();
        ui::dialog::confirm(
            cx,
            ui::dialog::Confirm {
                title: t("canvas.composer.discard").into(),
                text: t("canvasLibrary.discard").into(),
                ok: t("canvas.composer.discard").into(),
                danger: true,
                on_ok: Rc::new(move |window, cx| {
                    let _ = target.update(cx, |this, cx| {
                        this.library.editor = None;
                        this.focus.focus(window, cx);
                        cx.notify();
                    });
                }),
            },
        );
    }

    fn voice_fields(&self, edit: &Editor, p: Palette, cx: &Context<Self>) -> Div {
        let saving = self.library.saving();
        let model = self.library.speech.iter().find(|model| model["id"] == edit.voice["model"]);
        let selected = model.map(|model| text(&model["name"])).unwrap_or(text(&edit.voice["model"]));
        let voices = model.map(|model| array(&model["voices"])).unwrap_or_default();
        let current = voices
            .iter()
            .find(|v| v["id"] == edit.voice["spec"]["voice"])
            .map(|v| text(&v["name"]))
            .unwrap_or(text(&edit.voice["spec"]["voice"]));
        let choice = |id: &'static str, name: String, choice: Choices| {
            div()
                .id(id)
                .h_flex()
                .h(px(32.))
                .items_center()
                .px(px(8.))
                .rounded(px(9.))
                .bg(p.surface_hover)
                .child(div().flex_1().min_w_0().t_body().truncate().child(name))
                .child(icon("chevron-down", 14, p.secondary))
                .when(!saving, |el| {
                    el.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(form) = &mut this.library.editor {
                            form.choices = (form.choices != Some(choice)).then_some(choice);
                            form.voice_search = (form.choices == Some(Choices::Voices)).then(|| voices::Search::new(window, cx));
                            form.scroll.scroll_to_bottom();
                            cx.notify();
                        }
                    }))
                })
        };
        let mut body = div().v_flex().gap(px(6.)).child(label("canvasLibrary.voiceModel", p)).child(choice(
            "voice-model",
            if selected.is_empty() { t("canvasLibrary.noVoice") } else { selected.to_owned() },
            Choices::Models,
        ));
        if !voices.is_empty() {
            body = body.child(label("canvasLibrary.voice", p)).child(choice("character-voice", current.to_owned(), Choices::Voices));
        }
        if let Some(search) = &edit.voice_search
            && !saving
        {
            body = body.child(search.list(voices, &edit.voice["spec"]["voice"], p, cx));
        } else if edit.choices == Some(Choices::Models) && !saving {
            let options = std::iter::once((t("canvasLibrary.noVoice"), Value::Null)).chain(self.library.speech.iter().map(|model| {
                (
                    text(&model["name"]).to_owned(),
                    json!({"model":model["id"],"spec":{"operation":"speech","voice":model["voices"][0]["id"]}}),
                )
            }));
            body = body.child(div().id("voice-choices").max_h(px(154.)).overflow_y_scroll().children(options.enumerate().map(
                |(i, (name, value))| {
                    row(("voice-choice", i), "voice", name, p)
                        .when(edit.voice["model"] == value["model"], |row| row.child(icon("check", 16, p.accent)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(form) = &mut this.library.editor {
                                if form.voice["model"] != value["model"] {
                                    form.voice = value.clone();
                                    form.style.update(cx, |s, cx| s.set_value("", window, cx));
                                }
                                form.choices = None;
                                form.scroll.scroll_to_bottom();
                                cx.notify();
                            }
                        }))
                },
            )));
        }
        if let Some(model) = model {
            if model["style"] == true {
                body = body.child(label("canvas.audio.style", p)).child(multiline(&edit.style, 500, saving, p, cx));
            }
            if let (Some(min), Some(max)) = (model["speed"]["min"].as_f64(), model["speed"]["max"].as_f64())
                && max >= min
            {
                let speed = edit.voice["spec"]["speed"].as_f64().unwrap_or(1.);
                let change = |step: f64| {
                    cx.listener(move |this, _, _, cx| {
                        if let Some(form) = &mut this.library.editor {
                            form.voice["spec"]["speed"] = json!(((speed + step) * 100.).round().clamp(min * 100., max * 100.) / 100.);
                            cx.notify();
                        }
                    })
                };
                body = body.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().child(label("canvas.audio.speed", p)))
                        .child(button::outline("voice-slower", "−").small().disabled(saving || speed <= min).on_click(change(-0.05)))
                        .child(div().t_body().child(format!("{speed:.2}×")))
                        .child(button::outline("voice-faster", "+").small().disabled(saving || speed >= max).on_click(change(0.05))),
                );
            }
        }
        body
    }
}
