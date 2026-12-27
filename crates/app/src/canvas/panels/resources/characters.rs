//! 角色的造型图和参考音频可以单独放置，画布只记录各自的文件来源

use super::*;
use crate::canvas::media::Scope;

enum Change {
    Save,
    Delete,
    Append(String),
}

fn voice_name<'a>(character: &'a Value, models: &'a [Value]) -> &'a str {
    let voice = &character["voice"];
    let id = text(&voice["spec"]["voice"]);
    models
        .iter()
        .find(|model| model["id"] == voice["model"])
        .and_then(|model| array(&model["voices"]).iter().find(|v| v["id"] == id))
        .map(|voice| text(&voice["name"]))
        .unwrap_or(id)
}

impl Canvas {
    pub(super) fn fetch_characters(&mut self, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.loading_characters.is_some() || self.library.saving() {
            return;
        }
        let scope = Scope::new(self, cx);
        let client = scope.client.clone();
        self.library.loading_characters = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                tokio::join!(client.get::<Option<Vec<Value>>>("/api/characters"), client.get::<Option<Vec<Value>>>("/api/audio-models"))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.library.loading_characters = None;
                if !scope.current(this, cx) {
                    return;
                }
                let lib = &mut this.library;
                match result {
                    Ok((Err(Error::Unauthorized), _) | (_, Err(Error::Unauthorized))) => {
                        this.library = Library::default();
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    Ok((Ok(items), models)) => {
                        lib.characters = items.unwrap_or_default();
                        lib.character_error = false;
                        if let Ok(models) = models {
                            lib.speech = models
                                .unwrap_or_default()
                                .into_iter()
                                .filter(|model| model["operation"] == "speech" && !array(&model["voices"]).is_empty())
                                .collect();
                        }
                        if let Some(edit) = &mut lib.editor
                            && edit.existing()
                        {
                            let conflict = lib
                                .characters
                                .iter()
                                .find(|role| key(role) == edit.key)
                                .is_none_or(|role| role["updatedAt"] != edit.version);
                            edit.set_conflict(conflict);
                        }
                        this.load_thumbnails(cx);
                    }
                    _ => lib.character_error = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn matching_characters(&self, cx: &App) -> Vec<&Value> {
        let query = self.library.query(cx);
        self.library
            .characters
            .iter()
            .filter(|role| {
                query.is_empty()
                    || [text(&role["name"]), text(&role["description"]), voice_name(role, &self.library.speech)]
                        .into_iter()
                        .chain(array(&role["looks"]).iter().map(|look| text(&look["name"])))
                        .any(|value| value.to_lowercase().contains(&query))
            })
            .collect()
    }

    pub(super) fn character_row(&self, index: usize, role: &Value, width: f32, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let name = text(&role["name"]);
        let id = key(role).to_owned();
        let voice = voice_name(role, &self.library.speech);
        let mut items: Vec<_> = array(&role["looks"])
            .iter()
            .filter_map(|look| {
                let label = text(&look["name"]);
                Item::from_character(&look["media"], if label.is_empty() { name.to_owned() } else { format!("{name} · {label}") })
            })
            .collect();
        if let Some(sample) = Item::from_character(&role["sample"], t("canvasLibrary.sample")) {
            items.push(sample);
        }
        div()
            .id(("library-character", index))
            .v_flex()
            .pb(px(10.))
            .flex_none()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(34.))
                    .px(px(4.))
                    .gap(px(5.))
                    .child(div().min_w_0().truncate().t_body_strong().child(name.to_owned()))
                    .when(!voice.is_empty(), |el| {
                        el.child(icon("voice", 13, p.tertiary))
                            .child(div().min_w_0().truncate().t_caption().text_color(p.tertiary).child(voice.to_owned()))
                    })
                    .child(div().flex_1())
                    .child(tool("edit-character", "edit", "canvasLibrary.edit", false, p).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.edit_character(Some(&id), window, cx);
                        },
                    ))),
            )
            .when_else(
                items.is_empty(),
                |el| el.child(div().px(px(5.)).t_caption().text_color(p.tertiary).child(t("canvasLibrary.noLooks"))),
                |el| el.child(self.resource_tiles(Panel::Library, items.iter(), 4, width, cx)),
            )
    }

    pub(super) fn edit_character(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.library.saving() {
            return;
        }
        if id.is_none()
            && let Some(source) = self.library.picture.take()
        {
            if source.origin.current(self) && self.can_import(cx) {
                self.library.editor = Some(Editor::with_picture(source, window, cx));
            } else {
                toast::error(cx, t("canvas.history.changed"));
            }
            cx.notify();
            return;
        }
        let character = id.and_then(|id| self.library.characters.iter().find(|role| key(role) == id));
        if id.is_some() && character.is_none() {
            return;
        }
        self.library.editor = Some(Editor::new(character, window, cx));
        cx.notify();
    }

    pub(super) fn confirm_character_delete(&self, cx: &mut Context<Self>) {
        let Some(edit) = self.library.editor.as_ref().filter(|e| e.existing()) else { return };
        let target = cx.weak_entity();
        let id = edit.name.entity_id();
        let name = edit.name.read(cx).value().to_string();
        let request = ui::dialog::Confirm {
            title: t_with("canvasLibrary.deleteTitle", &[("name", name)]).into(),
            text: t("canvasLibrary.deleteText").into(),
            ok: t("canvasLibrary.delete").into(),
            danger: true,
            on_ok: Rc::new(move |_, cx| {
                let _ = target.update(cx, |this, cx| {
                    if this.library.editor.as_ref().is_some_and(|e| e.name.entity_id() == id) {
                        this.save_character(true, cx);
                    }
                });
            }),
        };
        ui::dialog::confirm(cx, request);
    }

    pub(super) fn save_character(&mut self, delete: bool, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.library.saving() {
            return;
        }
        let Some(edit) = &self.library.editor else { return };
        if delete && !edit.existing() || !delete && (!edit.valid(cx) || edit.origin.as_ref().is_some_and(|origin| !origin.current(self))) {
            return;
        }
        let change = if delete { Change::Delete } else { Change::Save };
        self.write_character(edit.key.clone(), edit.body(cx), change, edit.origin.clone(), cx);
    }

    pub(super) fn append_look(&mut self, id: &str, cx: &mut Context<Self>) {
        let lib = &self.library;
        if lib.character_error || lib.loading_characters.is_some() || lib.editor.is_some() || self.panel != Some(Panel::Library) {
            return;
        }
        let Some(source) = &lib.picture else { return };
        let Some(role) = lib.characters.iter().find(|role| key(role) == id) else { return };
        let body = json!({"name":"","asset":source.item.id()});
        self.write_character(id.to_owned(), body, Change::Append(text(&role["name"]).to_owned()), Some(source.origin.clone()), cx);
    }

    fn write_character(&mut self, id: String, body: Value, change: Change, origin: Option<media::Asset>, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.saving() {
            return;
        }
        let scope = Scope::new(self, cx);
        let delete = matches!(change, Change::Delete);
        let append = matches!(change, Change::Append(_));
        self.library.loading_characters = None;
        self.library.saving = Some(cx.spawn(async move |this, cx| {
            let review = scope.clone();
            let verify = origin.is_some();
            let target = id.clone();
            let version = body["updatedAt"].clone();
            let review = shotpoet_core::spawn(async move {
                review.profile().await?;
                if delete || append {
                    let latest = review.client.get::<Option<Vec<Value>>>("/api/characters").await?.unwrap_or_default();
                    let role = latest.iter().find(|item| key(item) == target);
                    let matches = role.is_some_and(|item| match &change {
                        Change::Append(name) => text(&item["name"]) == name,
                        _ => item["updatedAt"] == version,
                    });
                    if !matches {
                        return Err(Error::Status { status: 409, message: String::new() });
                    }
                }
                Ok(if verify { Some(review.snapshot().await) } else { None })
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let Ok(ready) = this.update(cx, |this, cx| {
                if !scope.current(this, cx) {
                    return Err(Error::WorkspaceGone);
                }
                if let (Some(origin), Some(snapshot)) = (origin, review?) {
                    origin.verify(this, snapshot, cx)?;
                }
                Ok(())
            }) else {
                return;
            };
            let client = scope.client.clone();
            let path = format!("/api/characters/{id}");
            let create = id.is_empty();
            let result = match ready {
                Err(error) => Err(error),
                Ok(()) => shotpoet_core::spawn(async move {
                    if delete {
                        client.call::<Value>(Method::DELETE, &path).await
                    } else if append {
                        client.post::<_, Value>(&format!("{path}/looks"), &body).await
                    } else if create {
                        client.post::<_, Value>("/api/characters", &body).await
                    } else {
                        client.put::<_, Value>(&path, &body).await
                    }
                })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new()))),
            };
            let _ = this.update(cx, |this, cx| {
                this.library.saving = None;
                if !scope.current(this, cx) {
                    this.cancel_close();
                    cx.notify();
                    return;
                }
                let lib = &mut this.library;
                match result {
                    Ok(item) if delete || (!key(&item).is_empty() && (create || key(&item) == id)) => {
                        if delete {
                            lib.characters.retain(|role| key(role) != id);
                        } else {
                            if let Some(role) = lib.characters.iter_mut().find(|role| key(role) == key(&item)) {
                                *role = item;
                            } else {
                                lib.characters.insert(0, item);
                            }
                            toast::show(cx, t(if append { "canvasLibrary.lookAdded" } else { "canvasLibrary.saved" }), true);
                        }
                        lib.picture = None;
                        lib.editor = None;
                        lib.reset_page();
                        this.load_thumbnails(cx);
                        if this.closing {
                            this.close(cx);
                        }
                    }
                    failure => {
                        this.cancel_close();
                        match failure {
                            Err(Error::Unauthorized) => {
                                this.library = Library::default();
                                this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                            }
                            Err(Error::Status { status: 409 | 404, .. }) if !id.is_empty() => {
                                if let Some(edit) = &mut this.library.editor {
                                    edit.set_conflict(true);
                                } else {
                                    toast::error(cx, t("canvas.history.changed"));
                                }
                                this.fetch_characters(cx);
                            }
                            Err(Error::Status { status: 400..=499, message } | Error::Server(message)) if !message.is_empty() => {
                                toast::error(cx, translate_server(&message))
                            }
                            _ => toast::error(cx, t(if delete { "canvasLibrary.deleteFailed" } else { "canvasLibrary.saveFailed" })),
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
