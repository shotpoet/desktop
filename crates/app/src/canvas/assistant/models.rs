//! 画布内各会话共用默认模型，消息中的模型引用只作用于该条消息

use super::*;
use crate::ui::{
    popup::{Align, BoundsCell, Place, Side, popup},
    switch,
};
use shotpoet_core::api::models::{InputMode, Kind, Model};

#[derive(Default)]
pub(super) struct Models {
    pub(super) supported: bool,
    pub(super) pending: bool,
    pub(super) tab: Option<Kind>,
    anchor: BoundsCell,
    refreshing: bool,
    image: String,
    video: String,
    revision: u64,
}

fn auto(id: &str) -> bool {
    id.is_empty() || id == "auto"
}

impl Models {
    fn automatic(&self) -> bool {
        auto(&self.image) && auto(&self.video)
    }
}

// 按画布默认模型创建的草稿需要能引用素材
fn eligible(model: &Model, kind: Kind) -> bool {
    model.kind == kind
        && !model.id.is_empty()
        && (model.capabilities_by_input.contains_key(&InputMode::Reference)
            || (kind == Kind::Image && !model.image_to_image && model.capabilities_by_input.contains_key(&InputMode::Image)))
}

fn default_id(models: &[Model], kind: Kind) -> &str {
    let mut options = models.iter().filter(|model| eligible(model, kind));
    options.clone().find(|model| model.is_default).or_else(|| options.next()).map_or("auto", |model| model.id.as_str())
}

pub(super) fn model_icon(model: &Model, store: &crate::store::AppStore, p: Palette) -> AnyElement {
    if let Some(image) = model.icon.as_ref().and_then(|info| store.image(&info.url)) {
        img(image).size(px(20.)).flex_none().object_fit(ObjectFit::Contain).into_any_element()
    } else {
        icon(if model.kind == Kind::Video { "type-video" } else { "image-sparkle" }, 18, p.secondary).into_any_element()
    }
}

impl Assistant {
    pub(in crate::canvas) fn model_revision(&self) -> u64 {
        self.models.revision
    }

    // 模型选择不计入画布版本，旧快照不能覆盖当前提交
    pub(in crate::canvas) fn read_models(&mut self, board: &Value, revision: u64) {
        let models = &mut self.models;
        if models.pending || revision != models.revision {
            return;
        }
        models.refreshing = false;
        let (Some(image), Some(video)) = (board["imageModel"].as_str(), board["videoModel"].as_str()) else {
            models.supported = false;
            models.tab = None;
            return;
        };
        models.supported = true;
        models.image = image.to_owned();
        models.video = video.to_owned();
    }
}

impl Canvas {
    fn dismiss_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.assistant.models.tab = None;
        if let Some(input) = &self.assistant.composer.input {
            input.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    fn pick_model(&mut self, pick: Option<(Kind, &str)>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || !self.can_import(cx) || self.assistant_saving() || self.board.is_empty() {
            return;
        }
        let choices = &self.store.read(cx).acct.models;
        let models = &mut self.assistant.models;
        if !models.supported || models.tab.is_none() || models.refreshing {
            return;
        }
        let before = (models.image.clone(), models.video.clone());
        let patch = if let Some((kind, id)) = pick {
            if models.automatic() || models.tab != Some(kind) || !choices.iter().any(|m| m.id == id && eligible(m, kind)) {
                return;
            }
            if kind == Kind::Image {
                models.image = id.to_owned();
                json!({"imageModel":id})
            } else {
                models.video = id.to_owned();
                json!({"videoModel":id})
            }
        } else {
            let default = |kind| if models.automatic() { default_id(choices, kind).to_owned() } else { "auto".to_owned() };
            let (image, video) = (default(Kind::Image), default(Kind::Video));
            if models.automatic() && auto(&image) && auto(&video) {
                return toast::error(cx, t("errors.generation.modelUnavailable"));
            }
            models.image = image;
            models.video = video;
            json!({"imageModel":models.image, "videoModel":models.video})
        };
        models.pending = true;
        if pick.is_some() {
            self.dismiss_models(window, cx);
        }
        let client = self.client(cx);
        let path = self.endpoint("models");
        let board = self.board.clone();
        let id = self.client_key.clone();
        let slug = self.slug.clone();
        let team = self.store.read(cx).account.workspace.as_ref().map(|team| team.key.clone());
        let epoch = self.access_epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = shotpoet_core::spawn(async move {
                let result = client.patch::<_, ()>(&path, &patch).await;
                if !matches!(result, Err(Error::Network(_) | Error::Status { status: 408 | 500..=599, .. })) {
                    return (result, None);
                }
                // 回执丢失时只核对写入的字段，同时读回队友设置的另一项
                match client.canvas_snapshot(&id, &slug, team.as_deref()).await {
                    Ok(snapshot) if key(&snapshot.board) == board && crate::canvas::sync::editable(&client, &snapshot.content) => {
                        let same = patch.as_object().is_some_and(|fields| fields.iter().all(|(k, v)| snapshot.board[k] == *v));
                        (if same { Ok(()) } else { result }, Some(snapshot.board))
                    }
                    Err(error @ (Error::Unauthorized | Error::Status { status: 403 | 404, .. })) => (Err(error), None),
                    _ => (result, None),
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                let models = &mut this.assistant.models;
                models.pending = false;
                models.revision += 1;
                let revision = models.revision;
                if let Ok((_, Some(snapshot))) = &saved {
                    this.assistant.read_models(snapshot, revision);
                } else if !matches!(saved, Ok((Ok(()), _))) {
                    (models.image, models.video) = before;
                }
                if !matches!(saved, Ok((Ok(()), _))) {
                    let failure = saved.ok().and_then(|(result, _)| result.err());
                    this.assistant_error(failure.as_ref(), false, cx);
                    let fallback = t("agent.workspace.settingsFailed");
                    toast::error(cx, failure.as_ref().map_or_else(|| fallback.clone(), |error| failure_text(error, &fallback)));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn assistant_models_button(&self, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let settings = &self.assistant.models;
        if !settings.supported || !self.agent_enabled(cx) {
            return None;
        }
        let automatic = settings.automatic();
        let store = self.store.read(cx);
        let name = |id: &str| {
            if auto(id) { t("agent.composer.auto") } else { store.model(id).map_or_else(|| id.to_owned(), |model| model.name.clone()) }
        };
        let summary = format!("{} · {}\n{} · {}", t("common.image"), name(&settings.image), t("common.video"), name(&settings.video));
        let button = div()
            .id("assistant-models")
            .relative()
            .h(px(30.))
            .h_flex()
            .items_center()
            .gap(px(4.))
            .px(px(7.))
            .min_w(px(32.))
            .rounded(px(9.))
            .t_caption()
            .when(!automatic, |button| button.bg(p.alpha1))
            .hover(|button| button.bg(p.surface_hover))
            .child(icon("cube", 18, if automatic { p.primary } else { p.accent }))
            .when(automatic, |button| button.child(div().min_w_0().truncate().child(t("agent.composer.auto"))))
            .child(settings.anchor.track())
            .tooltip(tooltip::detail(t("composer.models"), summary));
        Some(if self.assistant_saving() {
            button.opacity(0.5).into_any_element()
        } else {
            button
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.agent_enabled(cx) && !this.assistant_saving() {
                        this.assistant.models.tab = Some(Kind::Image);
                        this.store.update(cx, |store, cx| store.load_models(cx));
                        // 团队画布的默认模型只随完整快照返回
                        if this.store.read(cx).account.workspace.is_some() {
                            this.assistant.models.refreshing = true;
                            this.assistant.models.revision += 1;
                            this.load(true, cx);
                        }
                        cx.notify();
                    }
                }))
                .into_any_element()
        })
    }

    pub(super) fn assistant_models_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let settings = &self.assistant.models;
        let kind = settings.tab?;
        let automatic = settings.automatic();
        let p = cx.theme();
        let menu = cx.weak_entity();
        let toggle = switch::switch("assistant-model-auto", automatic, window, cx, move |_, window, cx| {
            let _ = menu.update(cx, |this, cx| this.pick_model(None, window, cx));
        });
        let mut tabs = div().h_flex().items_center().flex_none().gap(px(6.)).h(px(40.));
        for (key, value) in [("common.image", Kind::Image), ("common.video", Kind::Video)] {
            tabs = tabs.child(
                div()
                    .id(key)
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(9.))
                    .t_body()
                    .cursor_pointer()
                    .when(value == kind, |tab| tab.bg(p.surface_hover).text_color(p.accent))
                    .child(t(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assistant.models.tab = Some(value);
                        cx.notify();
                    })),
            );
        }
        let header = tabs.child(div().flex_1()).when(!settings.refreshing, |d| d.child(t("agent.composer.auto")).child(toggle));
        let store = self.store.read(cx);
        let models = &store.acct.models;
        let selected = if automatic {
            default_id(models, kind)
        } else if kind == Kind::Image {
            &settings.image
        } else {
            &settings.video
        };
        let enabled = !automatic && !self.assistant_saving();
        let mut list = div().id("assistant-model-choices").min_h_0().overflow_y_scroll().v_flex();
        let mut empty = true;
        for model in models.iter().filter(|model| !settings.refreshing && eligible(model, kind)) {
            empty = false;
            let id = model.id.clone();
            let row = crate::chat::model_row(
                SharedString::from(format!("assistant-model-{id}")),
                model_icon(model, store, p),
                model.name.clone(),
                None,
                selected == id,
                enabled,
                p,
            );
            list =
                list.child(row.when(enabled, |row| {
                    row.on_click(cx.listener(move |this, _, window, cx| this.pick_model(Some((kind, &id)), window, cx)))
                }));
        }
        if settings.refreshing && self.failed && !self.loading {
            list = list.child(
                button::outline("assistant-models-retry", t("common.retry"))
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.retry_board(cx))),
            );
        } else if empty {
            let label = if settings.refreshing || store.acct.models_loading {
                "canvas.addTo.loading"
            } else {
                "errors.generation.modelUnavailable"
            };
            list = list.child(div().p(px(12.)).t_caption().text_color(p.secondary).child(t(label)));
        }
        let body = div()
            .w(px(360.))
            .max_h(px((self.size.1 - 110.).clamp(128., 480.)))
            .v_flex()
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .p(px(10.))
            .text_color(p.primary)
            .child(header)
            .child(list);
        let this = cx.weak_entity();
        Some(popup(window, cx, settings.anchor.get(), Place::new(Side::Above, Align::Start, 8.).menu(), body, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.dismiss_models(window, cx));
        }))
    }
}
