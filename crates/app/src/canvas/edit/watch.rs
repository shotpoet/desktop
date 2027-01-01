//! 拉片先确认来源、时长与对白识别费用。新脚本与已有脚本走同一条有序写入队列

use super::*;
use crate::ui::{dialog, number::integer};
use shotpoet_core::agent::TranscriptionQuote;
use shotpoet_player::{MediaInfo, Source};

const MAX_SECONDS: u64 = 300;
const MAX_SHOTS: usize = 60;

#[derive(Clone, PartialEq)]
struct Target {
    board: String,
    node: String,
    script: bool,
    input: Value,
    revision: Value,
    asset: String,
    file: String,
}

#[derive(Default)]
pub(in crate::canvas) struct Watch(Option<Review>);

struct Review {
    target: Target,
    focus: FocusHandle,
    loading: Option<Task<()>>,
    media: Option<MediaInfo>,
    quote: Option<TranscriptionQuote>,
    chosen: bool,
}

impl Review {
    fn cost(&self) -> Option<(i64, bool)> {
        let info = self.media.as_ref().filter(|m| m.has_audio)?;
        let quote = self.quote.as_ref().filter(|q| q.available)?;
        let amount = (info.duration * quote.credits_per_minute as f64 / 60. - 1e-9).ceil().max(1.) as i64;
        Some((amount, amount <= quote.usable))
    }

    fn dialogue(&self) -> bool {
        self.chosen && self.cost().is_some_and(|(_, affordable)| affordable)
    }

    fn issue(&self) -> Option<String> {
        if self.loading.is_some() {
            return Some(t("canvasWatch.checking"));
        }
        let Some(media) = self.media.as_ref() else {
            return Some(t("canvasWatch.unreadable"));
        };
        if media.duration > MAX_SECONDS as f64 {
            let seconds = media.duration.ceil() as u64;
            let duration = format!("{}:{:02}", seconds / 60, seconds % 60);
            return Some(t_with("errors.generation.breakdownLong", &[("duration", duration), ("count", (MAX_SECONDS / 60).to_string())]));
        }
        None
    }
}

impl Canvas {
    pub(in crate::canvas) fn watch_output(&self, link: &Value) -> Option<(&Value, &Value)> {
        let source = self.node(link["node"].as_str()?)?;
        let index = link["index"].as_u64().unwrap_or(0) as usize;
        let out = match source["kind"].as_str()? {
            "asset" if index == 0 => output(source),
            "generation" => array(&source["generation"]["outputs"]).get(index).filter(|out| out["status"] == "succeeded")?,
            _ => return None,
        };
        if !out["deletedAt"].is_null() || !out["video"].as_str().is_some_and(|file| file.starts_with("/api/")) {
            return None;
        }
        Some((source, out))
    }

    fn watch_target(&self) -> Option<Target> {
        let [id] = self.selected.as_slice() else { return None };
        if !self.owner() || !self.realtime() || self.closing || self.denied || self.in_run(id) || self.working(id) {
            return None;
        }
        let node = self.node(id)?;
        let script = node["kind"] == "script";
        let link = if script {
            array(&node["inputs"]).iter().find(|i| self.watch_output(i).is_some())?.clone()
        } else {
            let mut link = input(node);
            if node["kind"] == "generation" {
                link["role"] = json!("ref");
            }
            link
        };
        let (source, out) = self.watch_output(&link)?;
        let fields = if script { self.copy_fields(node) } else { Value::Null };
        Some(Target {
            board: self.board.clone(),
            node: id.clone(),
            script,
            input: link,
            revision: json!([node["kind"], node["output"], node["versions"], source["generation"]["key"], fields]),
            asset: out["id"].as_str()?.to_owned(),
            file: out["video"].as_str()?.to_owned(),
        })
    }

    fn watch_current(&self, target: &Target) -> bool {
        if self.watch_target().as_ref() != Some(target) {
            return false;
        }
        // 等本机脚本保存完再核对服务器上的文本和分镜
        !target.script || self.busy || self.loading || self.node(&target.node).is_some_and(|n| inspector::fields(n) == self.copy_fields(n))
    }

    pub(in crate::canvas) fn prepare_watch(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.watch_target() else {
            toast::error(cx, t("canvasWatch.unreadable"));
            return;
        };
        self.pause_cut(cx);
        self.flush_inspector(cx);
        self.panel = None;
        self.anchor = None;
        self.sources.clear();
        let client = self.client(cx);
        let (url, headers) = client.file_source(&target.file);
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        let asset = target.asset.clone();
        let focus = cx.focus_handle();
        let key = focus.clone();
        let loading = cx.spawn(async move |this, cx| {
            let quote = shotpoet_core::spawn(async move { client.edit_api(true).transcription_quote().await });
            let local = shotpoet_core::spawn(async move { workspace?.locate(&asset, None).await.ok().flatten() }).await.ok().flatten();
            let source = local.map(Source::path).unwrap_or_else(|| Source::url(url, headers));
            let info = shotpoet_player::probe_async(source).await.ok().filter(|m| m.has_video && m.duration.is_finite() && m.duration > 0.);
            let quote = quote.await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.breakdown.0.as_mut().filter(|s| s.focus == key) else { return };
                if matches!(quote, Ok(Err(Error::Unauthorized))) {
                    this.breakdown = Watch::default();
                    this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    cx.notify();
                    return;
                }
                state.loading = None;
                state.media = info;
                state.quote = quote.ok().and_then(Result::ok);
                cx.notify();
            });
        });
        self.breakdown = Watch(Some(Review { target, focus, loading: Some(loading), media: None, quote: None, chosen: true }));
        cx.notify();
    }

    fn close_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.breakdown = Watch::default();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn start_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.breakdown.0.as_ref() else { return };
        if self.busy || self.loading || self.failed || review.issue().is_some() {
            return;
        }
        if !self.watch_current(&review.target) {
            self.close_watch(window, cx);
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        let target = review.target.clone();
        let body = json!({"language": crate::i18n::language().code(),"dialogue":review.dialogue()});
        self.close_watch(window, cx);
        if target.script {
            self.save_and_send(Method::POST, "breakdown", body, cx);
        } else {
            let id = new_key();
            self.place_and_run(json!({"key": id, "kind":"script","text":"","inputs":[target.input]}), "breakdown", body, cx);
        }
    }

    fn watch_options(&self, review: &Review, cx: &Context<Self>) -> Option<Div> {
        let p = cx.theme();
        let info = review.media.as_ref()?;
        let duration = t_with("composer.seconds", &[("seconds", crate::ui::number::decimal(info.duration, 1))]);
        let mut section = div().v_flex().gap(px(8.)).pt(px(14.)).border_t_1().border_color(p.border).child(
            div()
                .h_flex()
                .gap(px(10.))
                .items_center()
                .child(icon("type-video", 16, p.secondary))
                .child(div().flex_1().min_w_0().truncate().t_small().child(title(self.node(review.target.input["node"].as_str()?)?)))
                .child(div().t_small().text_color(p.secondary).child(duration)),
        );
        if !info.has_audio {
            return Some(section.child(div().t_caption().text_color(p.secondary).child(t("canvasWatch.silent"))));
        }
        if review.quote.is_none() {
            return Some(section.child(div().t_caption().text_color(p.warning).child(t("canvasWatch.noQuote"))));
        }
        if let Some((cost, affordable)) = review.cost() {
            let chosen = review.dialogue();
            section = section
                .child(
                    div()
                        .id("watch-dialogue")
                        .h_flex()
                        .gap(px(10.))
                        .items_center()
                        .py(px(4.))
                        .child(icon(if chosen { "checkbox-checked" } else { "checkbox" }, 16, if chosen { p.accent } else { p.secondary }))
                        .child(div().flex_1().min_w_0().t_body().child(t("canvas.script.dialogue")))
                        .child(icon("credit-solid", 14, p.secondary))
                        .child(div().t_small().text_color(p.secondary).child(integer(cost)))
                        .when(!affordable, |d| d.opacity(0.5))
                        .when(affordable, |d| {
                            d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                if let Some(review) = &mut this.breakdown.0 {
                                    review.chosen = !review.chosen;
                                    cx.notify();
                                }
                            }))
                        }),
                )
                .child(div().t_caption().text_color(if affordable { p.secondary } else { p.warning }).child(t(if affordable {
                    "canvas.script.dialogueNote"
                } else {
                    "common.notEnoughCredits"
                })));
        }
        Some(section)
    }

    pub(in crate::canvas) fn watch_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.breakdown.0.as_ref()?;
        if !self.watch_current(&state.target) {
            self.close_watch(window, cx);
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        if !state.focus.is_focused(window) {
            state.focus.focus(window, cx);
        }
        let p = cx.theme();
        let loading = state.loading.is_some();
        let retry = !loading && (state.media.is_none() || (state.quote.is_none() && state.media.as_ref().is_some_and(|m| m.has_audio)));
        let issue = state.issue();
        let disabled = issue.is_some() || self.busy || self.loading || self.failed;
        let note = t_with("canvas.script.watchNote", &[("minutes", (MAX_SECONDS / 60).to_string()), ("shots", MAX_SHOTS.to_string())]);
        let panel = div()
            .id("canvas-watch-panel")
            .track_focus(&state.focus)
            .w(px(440f32.min(f32::from(window.viewport_size().width) - 32.)))
            .v_flex()
            .p(px(28.))
            .gap(px(16.))
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .child(div().t_title().child(t("canvas.script.fromVideo")))
            .child(div().t_small().text_color(p.secondary).child(note))
            .children(self.watch_options(state, cx))
            .children(issue.map(|text| div().t_small().text_color(if loading { p.secondary } else { p.warning }).child(text)))
            .child(
                div()
                    .h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .when(retry, |d| {
                        d.child(
                            button::outline("retry-watch", t("common.retry"))
                                .on_click(cx.listener(|this, _, _, cx| this.prepare_watch(cx))),
                        )
                    })
                    .child(
                        button::outline("cancel-watch", t("common.cancel"))
                            .on_click(cx.listener(|_, _, window, cx| crate::ui::dialog::leave_in(window, cx, Self::close_watch))),
                    )
                    .child(
                        button::dark("start-watch", t("canvas.script.watchStart"))
                            .busy(disabled)
                            .on_click(cx.listener(|this, _, window, cx| this.start_watch(window, cx))),
                    ),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_watch(window, cx);
                }
                cx.stop_propagation();
            }));
        let target = cx.weak_entity();
        Some(dialog::modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |_, cx| crate::ui::dialog::leave_in(window, cx, Self::close_watch));
        }))
    }
}
