//! 精修卡和检查器共用的预算与确认弹窗。选中输出和卡片指定的输出分别校验

mod quote;
mod view;

use super::*;
use crate::stages::storyboard::player::ShotPlayer;
use gpui_kit::component::input::TextareaState;
pub(super) use quote::Tool;
use quote::{Bill, source};
use shotpoet_player::Source;

pub(super) struct Review {
    tool: Tool,
    board: String,
    node: String,
    generation: Value,
    chosen: Value,
    index: Option<u64>,
    output: Value,
    prompt: Entity<TextareaState>,
    version: String,
    factor: u64,
    resolution: String,
    smooth: bool,
    count: i64,
    seconds: Option<f64>,
    loading: Option<Task<()>>,
    player: Option<Entity<ShotPlayer>>,
    focus: FocusHandle,
    checking: Option<Bill>,
    sent: Option<(Value, String)>,
    error: Option<String>,
}

pub(super) fn selected(node: &Value, index: Option<u64>) -> Option<&Value> {
    let out = match (node["kind"].as_str()?, index) {
        ("asset", None | Some(0)) | ("generation", None) => output(node),
        ("generation", Some(index)) => array(&node["generation"]["outputs"]).get(usize::try_from(index).ok()?)?,
        _ => return None,
    };
    (out["status"] == "succeeded" && out["deletedAt"].is_null() && out["id"].is_string()).then_some(out)
}

fn poster(out: &Value) -> Option<&str> {
    out["image"].as_str().or_else(|| if out["video"].is_string() { None } else { source(out) }).filter(|s| s.starts_with("/api/files/"))
}

impl Review {
    fn valid(&self, canvas: &Canvas) -> bool {
        if !canvas.owner()
            || canvas.board != self.board
            || canvas.selected.len() != 1
            || canvas.selected[0] != self.node
            || !canvas.boxes.contains_key(&self.node)
        {
            return false;
        }
        let Some(node) = canvas.node(&self.node) else { return false };
        node["generation"]["key"] == self.generation
            && node["chosen"] == self.chosen
            && selected(node, self.index).is_some_and(|out| {
                ["id", "width", "height", "fps", "video", "file", "image"].iter().all(|key| out[*key] == self.output[*key])
            })
    }

    fn funds(&self, bill: &Bill, store: &AppStore) -> Option<String> {
        if bill.total > store.generation_balance() {
            return Some(t("composer.notEnoughCredits"));
        }
        if let Some(team) = &store.account.workspace
            && let Some(cap) = team.cap
            && bill.total > cap.saturating_sub(team.used).max(0)
        {
            return Some(t("composer.memberCapShort"));
        }
        None
    }

    fn load_video(&mut self, store: &Entity<AppStore>, cx: &mut Context<Canvas>) {
        let store = store.read(cx);
        let Some(file) = source(&self.output) else { return };
        let (url, headers) = store.client.file_source(file);
        let asset = self.output["id"].as_str().unwrap_or_default().to_owned();
        let workspace = store.local.as_ref().map(|s| s.workspace.clone());
        let focus = self.focus.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let path = shotpoet_core::spawn(async move { workspace?.locate(&asset, None).await.ok().flatten() }).await.ok().flatten();
            let source = path.map(Source::path).unwrap_or_else(|| Source::url(url, headers));
            let media = shotpoet_player::probe_async(source.clone())
                .await
                .ok()
                .filter(|m| m.has_video && m.duration.is_finite() && m.duration > 0.);
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.studio.review.as_mut().filter(|s| s.focus == focus) else { return };
                state.loading = None;
                if let Some(info) = media {
                    state.seconds = Some(info.duration);
                    let image = poster(&state.output).and_then(|path| this.store.read(cx).image(path)).map(ImageSource::from);
                    let ratio = info.width.max(1) as f32 / info.height.max(1) as f32;
                    state.player = Some(cx.new(|cx| ShotPlayer::new(source, image, ratio, info.duration, cx)));
                }
                cx.notify();
            });
        }));
    }
}

impl Canvas {
    pub(super) fn open_refine_dialog(&mut self, tool: Tool, index: Option<u64>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.owner() || self.studio.active() || self.studio.saving || self.fetching || self.closing || self.selected.len() != 1 {
            return false;
        }
        let Some(node) = self.node(&self.selected[0]) else { return false };
        let Some(out) = selected(node, index).filter(|out| tool.available(out, &self.studio.quote)) else { return false };
        let prompt = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("common.refine.keepPlaceholder")));
        cx.subscribe(&prompt, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(review) = &mut this.studio.review {
                    review.error = None;
                }
                cx.notify();
            }
        })
        .detach();
        let mut review = Review {
            tool,
            board: self.board.clone(),
            node: key(node).to_owned(),
            generation: node["generation"]["key"].clone(),
            chosen: node["chosen"].clone(),
            index,
            output: out.clone(),
            prompt,
            version: String::new(),
            factor: 2,
            resolution: String::new(),
            smooth: false,
            count: 4,
            seconds: None,
            loading: None,
            player: None,
            focus: cx.focus_handle(),
            checking: None,
            sent: None,
            error: None,
        };
        review.select_defaults(&self.studio.quote);
        if let Some(path) = poster(out) {
            self.store.update(cx, |store, cx| store.ensure_images(vec![path.to_owned()], cx));
        }
        if tool == Tool::Video {
            review.load_video(&self.store, cx);
        }
        self.flush_inspector(cx);
        self.pause_cut(cx);
        self.panel = None;
        self.anchor = None;
        review.focus.focus(window, cx);
        self.studio.review = Some(review);
        self.store.update(cx, |s, cx| s.load_profile(cx));
        self.fetch_refinement(cx);
        cx.notify();
        true
    }

    fn dismiss_refinement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.studio.saving {
            self.close_photo(false, cx);
            self.focus.focus(window, cx);
        }
    }

    fn retry_refinement(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.studio.review else { return };
        if self.studio.saving || state.checking.is_some() {
            return;
        }
        state.error = None;
        if state.tool == Tool::Video && state.seconds.is_none() {
            state.load_video(&self.store, cx);
        }
        self.fetch_refinement(cx);
        if self.failed {
            self.refresh(cx);
        }
        self.store.update(cx, |s, cx| s.load_profile(cx));
        cx.notify();
    }

    fn confirm_refinement(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.studio.review else { return };
        if self.studio.saving
            || self.studio.quoting.is_some()
            || self.studio.quote_failed
            || self.busy
            || self.failed
            || self.closing
            || review.checking.is_some()
            || review.prompt.read(cx).is_composing()
            || !review.valid(self)
        {
            return;
        }
        let Ok(bill) = review.bill(&self.studio.quote, cx) else { return };
        if review.funds(&bill, self.store.read(cx)).is_some() {
            return;
        }
        let review = self.studio.review.as_mut().unwrap();
        review.error = None;
        review.checking = Some(bill);
        self.refresh(cx);
        cx.notify();
    }

    /// 画布增量同步完成后核对原件和价格，服务端只接收用户确认过的单价上限
    fn submit_refinement(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.studio.review.as_ref() else { return };
        if self.loading || self.busy || self.studio.saving || self.refresh_pending && !self.failed || review.checking.is_none() {
            return;
        }
        let valid = review.valid(self) && !self.failed && !self.closing && !self.studio.quote_failed;
        let bill = review.bill(&self.studio.quote, cx).ok().filter(|bill| review.funds(bill, self.store.read(cx)).is_none());
        let review = self.studio.review.as_mut().unwrap();
        let Some(mut accepted) = review.checking.take() else { return };
        if !valid || bill.as_ref() != Some(&accepted) {
            review.error = Some(t(if self.failed { "canvas.chat.syncFailed" } else { "canvas.history.changed" }));
            return;
        }
        let request = review
            .sent
            .as_ref()
            .filter(|(body, _)| body == &accepted.body)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| format!("{}-{}", self.client_key, new_key()));
        review.sent = Some((accepted.body.clone(), request.clone()));
        accepted.body["requestId"] = json!(request);
        let node = review.node.clone();
        let client = self.client(cx);
        self.studio.saving = true;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.post::<_, Value>("/api/refinements", &accepted.body).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.studio.saving = false;
                if !this.owner() {
                    return;
                }
                if let Ok(Ok(ref reply)) = result
                    && this.receive_refinement(reply, &node, cx)
                {
                    return;
                }
                let message = match result {
                    Ok(Err(Error::Unauthorized)) => {
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        return;
                    }
                    Ok(Err(e)) if !e.to_string().is_empty() => translate_server(&e.to_string()),
                    _ => t("canvas.picture.failed"),
                };
                if let Some(review) = &mut this.studio.review {
                    review.error = Some(message);
                } else {
                    toast::error(cx, message);
                }
                this.fetch_refinement(cx);
                this.store.update(cx, |s, cx| s.load_profile(cx));
                cx.notify();
            });
        })
        .detach();
    }
}
