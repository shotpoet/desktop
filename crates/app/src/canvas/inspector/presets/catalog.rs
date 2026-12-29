//! 团队预设随当前工作区读取，每次修改、删除前核对打开表单时的内容

use super::*;
use crate::store::{SessionExpired, assets::failure_text};
use shotpoet_core::api::{Client, Error};

const PATH: &str = "/api/presets";

async fn list(client: &Client) -> Result<Vec<Preset>, Error> {
    client.check_workspace().await?;
    client.get(PATH).await
}

fn matches_input(item: &Preset, data: &Value) -> bool {
    data["name"] == item.name && data["text"] == item.text
}

/// 修改前核对原文，提交后核对团队实际保存的内容。没有回执时不重复写入
async fn save(
    client: &Client,
    mut before: Vec<Preset>,
    original: Option<&Preset>,
    data: Option<&Value>,
) -> Result<Option<Vec<Preset>>, Error> {
    let write = if let Some(old) = original {
        let current = before.iter().find(|item| item.key == old.key);
        if data.is_none() && current.is_none() || current.zip(data).is_some_and(|(item, data)| matches_input(item, data)) {
            return Ok(Some(before));
        }
        if current != Some(old) {
            return Ok(None);
        }
        let path = format!("{PATH}/{}", old.key);
        match data {
            Some(data) => client.patch::<_, Preset>(&path, data).await.map(|_| ()),
            None => client.call::<()>(Method::DELETE, &path).await,
        }
    } else if let Some(data) = data {
        match client.post::<_, Preset>(PATH, data).await {
            Ok(item) => {
                before.insert(0, item);
                return Ok(Some(before));
            }
            Err(error) => Err(error),
        }
    } else {
        return Err(Error::Server(String::new()));
    };
    let pending = match write {
        Err(error @ (Error::Network(_) | Error::Decode(_) | Error::Server(_) | Error::Status { status: 408 | 500.., .. })) => Some(error),
        Err(error) => return Err(error),
        Ok(()) => None,
    };
    let after = list(client).await?;
    let confirmed = match original {
        Some(old) => {
            let current = after.iter().find(|item| item.key == old.key);
            match data {
                Some(data) => current.is_some_and(|item| matches_input(item, data)),
                None => current.is_none(),
            }
        }
        None => data.is_some_and(|data| after.iter().any(|item| matches_input(item, data) && !before.iter().any(|p| p.key == item.key))),
    };
    if confirmed {
        Ok(Some(after))
    } else if let Some(error) = pending {
        Err(error)
    } else {
        Ok(None)
    }
}

fn summary(editor: &TextareaState) -> String {
    let parts = prompt::parts(&editor.content());
    let mut text = String::new();
    for part in array(&parts) {
        if let Some(s) = part.as_str() {
            text.push_str(s);
        } else if part["mark"].is_null() {
            text.push(' ');
            text.push_str(prompt::as_token(part).label().trim_start_matches('@'));
            text.push(' ');
        }
    }
    text.split(' ').filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ").trim().to_owned()
}

impl Canvas {
    fn preset_request(&self, id: &Arc<()>, cx: &App) -> bool {
        self.inspector
            .presets
            .session
            .as_ref()
            .is_some_and(|s| s.request.as_ref().is_some_and(|current| Arc::ptr_eq(current, id)) && s.scope.is_some() && s.valid(self, cx))
    }

    pub(super) fn load_presets(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.inspector.presets.session.as_ref().filter(|s| !s.writing && s.valid(self, cx)) else { return };
        let Some(client) = session.scope.as_ref().map(|s| s.client.clone()) else { return };
        let id = Arc::new(());
        let session = self.inspector.presets.session.as_mut().unwrap();
        session.request = Some(id.clone());
        session.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                shotpoet_core::spawn(async move { list(&client).await }).await.unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if !this.preset_request(&id, cx) {
                    return;
                }
                let session = this.inspector.presets.session.as_mut().unwrap();
                session.request = None;
                match result {
                    Ok(items) => {
                        session.saved = items.into_iter().map(Arc::new).collect();
                        if let Stage::Pick { start, query, active, choices } = &session.stage {
                            let previous = choices.get(*active).filter(|_| *active > 0).cloned();
                            session.pick(*start, query.clone(), cx);
                            if let Some(previous) = previous
                                && let Stage::Pick { choices, active, .. } = &mut session.stage
                                && let Some(index) = choices.iter().position(|choice| *choice == previous)
                            {
                                *active = index;
                                session.scroll.scroll_to_item(index);
                            }
                        }
                    }
                    Err(Error::Unauthorized) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    Err(error) => session.error = Some(failure_text(&error, &t("composer.presets.loadFailed"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn preset_form(&mut self, original: Option<Arc<Preset>>, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.inspector.presets.session.as_ref().filter(|s| s.valid(self, cx) && s.scope.is_some() && !s.writing) else {
            return;
        };
        let name = cx.new(|cx| InputState::new(window, cx).validate(|text, _| text.encode_utf16().count() <= 60));
        let text = cx.new(|cx| TextareaState::new(window, cx));
        let initial = match &original {
            Some(preset) => preset.text.clone(),
            None if !back => summary(session.editor.read(cx)),
            None => String::new(),
        };
        text.update(cx, |s, cx| s.set_value(initial, window, cx));
        name.update(cx, |s, cx| {
            if let Some(preset) = &original {
                s.set_value(preset.name.clone(), window, cx);
            }
            s.focus(window, cx);
        });
        cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        cx.subscribe(&text, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        let session = self.inspector.presets.session.as_mut().unwrap();
        session.error = None;
        session.request = None;
        let initial = (name.read(cx).value(), text.read(cx).value());
        session.stage = Stage::Form(Form { original, name, text, initial, back, conflict: false });
        cx.notify();
    }

    pub(super) fn write_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.close_guard.confirming(cx) {
            return;
        }
        let Some(session) = self.inspector.presets.session.as_ref().filter(|s| s.valid(self, cx) && !s.writing) else { return };
        let Some(client) = session.scope.as_ref().map(|s| s.client.clone()) else { return };
        let (original, body) = match &session.stage {
            Stage::Form(form) if form.ready(cx) => {
                let name = form.name.read(cx).value();
                let text = form.text.read(cx).value();
                (form.original.clone().filter(|_| !form.conflict), Some(json!({"name":name.trim(),"text":text.trim()})))
            }
            Stage::Delete(item) => (Some(item.clone()), None),
            _ => return,
        };
        let id = Arc::new(());
        let session = self.inspector.presets.session.as_mut().unwrap();
        session.request = Some(id.clone());
        session.writing = true;
        session.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let reader = client.clone();
            let check =
                shotpoet_core::spawn(async move { list(&reader).await }).await.unwrap_or_else(|_| Err(Error::Server(String::new())));
            if !matches!(this.update_in(cx, |this, _, cx| this.preset_request(&id, cx)), Ok(true)) {
                return;
            }
            let deleting = body.is_none();
            let existing = original.is_some();
            let result = match check {
                Ok(before) => shotpoet_core::spawn(async move { save(&client, before, original.as_deref(), body.as_ref()).await })
                    .await
                    .unwrap_or_else(|_| Err(Error::Server(String::new()))),
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.preset_request(&id, cx) {
                    return;
                }
                let session = this.inspector.presets.session.as_mut().unwrap();
                session.request = None;
                session.writing = false;
                match result {
                    Ok(Some(items)) => {
                        session.saved = items.into_iter().map(Arc::new).collect();
                        if !deleting {
                            toast::show(cx, t("composer.presets.done"), true);
                        }
                        if matches!(&session.stage, Stage::Form(Form { back: false, .. })) {
                            this.finish_dismiss_preset(window, cx);
                        } else {
                            session.stage = Stage::List;
                            session.focus.focus(window, cx);
                        }
                    }
                    Ok(None) | Err(Error::Status { status: 404, .. }) if existing => {
                        if let Stage::Form(form) = &mut session.stage {
                            form.conflict = true;
                            session.error = Some(t("composer.presets.changed"));
                        } else {
                            session.stage = Stage::List;
                            session.error = Some(t("composer.presets.deleteChanged"));
                        }
                    }
                    Err(Error::Unauthorized) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    Ok(None) => session.error = Some(t("composer.presets.saveFailed")),
                    Err(error) => {
                        let fallback = if deleting { "composer.presets.deleteFailed" } else { "composer.presets.saveFailed" };
                        session.error = Some(failure_text(&error, &t(fallback)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
