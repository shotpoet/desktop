//! 画布视频节点沿用剪辑台的预览和选区，未提交的选区不持有视频和解码器

use super::*;

pub(crate) enum Action {
    Retry,
    Confirm,
}

impl EventEmitter<Action> for EraseDialog {}

pub(crate) struct Draft {
    pub(super) mode: Mode,
    pub(super) time: f64,
    pub(super) boxes: Vec<Area>,
    pub(super) ranges: Vec<Interval>,
}

impl Draft {
    pub(crate) fn new(precise: bool, time: f64) -> Self {
        Self { mode: if precise { Mode::Precise } else { Mode::Auto }, time, boxes: vec![], ranges: vec![] }
    }
}

pub(crate) struct Request {
    pub(crate) precise: bool,
    pub(crate) boxes: Vec<Area>,
    pub(crate) ranges: Vec<Interval>,
    pub(crate) rate: i64,
    pub(crate) credits: i64,
}

pub(crate) fn precise_rate(quote: &EraseQuote, edge: u32) -> i64 {
    quote.precise.iter().find(|tier| tier.edge == 0 || edge <= tier.edge).map_or(0, |tier| tier.credits_per_minute)
}

impl EraseDialog {
    pub(crate) fn draft(&self) -> Draft {
        Draft { mode: self.mode, time: self.time, boxes: self.boxes.clone(), ranges: self.ranges.clone() }
    }

    pub(crate) fn set_pending(&mut self, pending: bool, error: Option<String>, cx: &mut Context<Self>) {
        self.pending = pending;
        self.error = error;
        self.drag = None;
        self.drawing = None;
        cx.notify();
    }

    pub(crate) fn update_quote(&mut self, quote: EraseQuote, cx: &mut Context<Self>) -> i64 {
        self.quote = quote;
        cx.notify();
        self.rate()
    }

    pub(super) fn credits(&self) -> i64 {
        (((self.duration - 1e-6).ceil() * self.rate() as f64 / 60.).ceil() as i64).max(1)
    }

    pub(super) fn issue(&self, cx: &App) -> Option<String> {
        if self.failed {
            return Some(t_with("agent.editing.sourceFailed.video", &[("name", self.name.clone())]));
        }
        let info = self.decoder.as_ref()?.info();
        let precise = self.mode == Mode::Precise;
        if self.rate() <= 0 {
            return Some(t(if precise { "errors.generation.preciseUnavailable" } else { "errors.generation.eraseUnavailable" }));
        }
        if self.clip.as_ref().is_some_and(|(_, _, video)| video.is_empty()) {
            return Some(t_with("agent.editing.sourceFailed.video", &[("name", self.name.clone())]));
        }
        if self.duration > 600. {
            let key = if precise { "errors.generation.preciseTooLong" } else { "errors.generation.eraseTooLong" };
            return Some(t_with(key, &[("count", "10".into())]));
        }
        if info.width.max(info.height) > if precise { 3840 } else { 2560 } {
            return Some(t(if precise { "errors.generation.preciseTooLarge" } else { "errors.generation.eraseTooLarge" }));
        }
        if precise && self.ranges.last().is_some_and(|range| range.end > self.duration) {
            return Some(t_with("errors.generation.preciseRanges", &[("count", selection::MAX_RANGES.to_string())]));
        }
        let store = self.store.read(cx);
        if store.generation_balance() < self.credits() {
            return Some(t("composer.notEnoughCredits"));
        }
        let remaining = store.spendable_credits();
        (remaining < self.credits()).then(|| t_with("errors.team.memberCap", &[("count", remaining.to_string())]))
    }

    pub(super) fn ready(&self, cx: &App) -> bool {
        !self.pending && self.image.is_some() && self.issue(cx).is_none() && (self.mode == Mode::Auto || !self.boxes.is_empty())
    }

    pub(crate) fn request(&self, cx: &App) -> Option<Request> {
        self.ready(cx).then(|| Request {
            precise: self.mode == Mode::Precise,
            boxes: if self.mode == Mode::Auto { vec![] } else { self.boxes.clone() },
            ranges: if self.mode == Mode::Precise { self.ranges.clone() } else { vec![] },
            rate: self.rate(),
            credits: self.credits(),
        })
    }

    pub(super) fn dismiss(&self, cx: &mut Context<Self>) {
        if !self.pending {
            cx.emit(Close);
        }
    }

    pub(super) fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some((edit, item, video)) = &self.clip else {
            if self.ready(cx) {
                cx.emit(Action::Confirm)
            }
            return;
        };
        let Some(request) = self.request(cx) else { return };
        let Some(check) = self.store.read(cx).review_erasure(edit, item, video, request.credits) else {
            self.set_pending(false, Some(t("canvasCuts.review")), cx);
            return;
        };
        self.set_pending(true, None, cx);
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |this, cx| {
                let quote = match result {
                    Ok(Ok(quote)) => quote,
                    error => {
                        let message = match error {
                            Ok(Err(error)) => crate::i18n::translate_server(&error.to_string()),
                            _ => t("canvasErase.retry"),
                        };
                        this.set_pending(false, Some(message), cx);
                        this.store.update(cx, |store, cx| store.refresh_clip_review(cx));
                        return;
                    }
                };
                let rate = this.update_quote(quote.clone(), cx);
                this.store.update(cx, |store, _| store.editing.erase_quote = Some(quote));
                if request.rate != rate || request.credits != this.credits() {
                    this.set_pending(false, Some(t("canvasErase.changed")), cx);
                    return;
                }
                this.set_pending(false, None, cx);
                if !this.ready(cx) {
                    return;
                }
                let Some((edit, item, video)) = &this.clip else { return };
                if this.store.update(cx, |store, cx| store.erase_clip(edit, item, video, request, cx)) {
                    cx.emit(Close);
                } else {
                    this.set_pending(false, Some(t("canvasCuts.review")), cx);
                }
            });
        })
        .detach();
    }
}
