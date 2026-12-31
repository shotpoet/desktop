//! 视频节点的字幕擦除和精确擦除。选区按输出和工具保留，提交后新建下游节点

use super::*;
use crate::stages::editing::erase::{Action, Close, Draft, EraseDialog, Request, precise_rate};
use shotpoet_core::api::canvas::erase::EraseQuote;

mod submit;

#[derive(Default)]
pub(in crate::canvas) struct EraseState {
    quote: Option<EraseQuote>,
    quoting: Option<Task<()>>,
    failed: bool,
    active: Option<Editor>,
    drafts: HashMap<(String, String, bool), Resume>,
}

struct Resume {
    draft: Draft,
    sent: Option<(Value, String)>,
}

impl EraseState {
    pub(in crate::canvas) fn active(&self) -> bool {
        self.active.is_some()
    }
}

struct Editor {
    board: String,
    video: Original,
    version: Value,
    chosen: Value,
    precise: bool,
    dialog: Entity<EraseDialog>,
    sent: Option<(Value, String)>,
}

impl Editor {
    fn matches(&self, node: &Value) -> bool {
        key(node) == self.video.node
            && self.version == node["generation"]["key"]
            && self.chosen == node["chosen"]
            && layout::output_ready(output(node))
            && Original::video(node)
                .is_some_and(|video| video.index == self.video.index && video.output == self.video.output && video.url == self.video.url)
    }

    fn valid(&self, canvas: &Canvas) -> bool {
        canvas.owner()
            && canvas.board == self.board
            && canvas.selected.len() == 1
            && canvas.selected[0] == self.video.node
            && canvas.boxes.contains_key(&self.video.node)
            && canvas.node(&self.video.node).is_some_and(|node| !canvas.in_run(&self.video.node) && self.matches(node))
    }
}

fn available(quote: &EraseQuote, node: &Value, precise: bool) -> bool {
    if !precise {
        return quote.available && quote.credits_per_minute > 0;
    }
    let out = output(node);
    let edge = num(&out["width"]).min(num(&out["height"])) as u32;
    precise_rate(quote, edge) > 0
}

impl Canvas {
    pub(in crate::canvas) fn fetch_erase_quote(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.eraser.quoting.is_some() {
            return;
        }
        let client = self.client(cx);
        let epoch = self.access_epoch;
        self.eraser.quoting = Some(cx.spawn(async move |this, cx| {
            let reply = shotpoet_core::spawn(async move { client.erase_quote().await }).await;
            let _ = this.update(cx, |this, cx| {
                if epoch != this.access_epoch || !this.owner() {
                    return;
                }
                this.eraser.quoting = None;
                this.eraser.failed = false;
                match reply {
                    Ok(Ok(quote)) => {
                        if let Some(editor) = &this.eraser.active {
                            editor.dialog.update(cx, |dialog, cx| dialog.update_quote(quote.clone(), cx));
                        }
                        this.eraser.quote = Some(quote);
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => this.eraser.failed = true,
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::canvas) fn can_erase(&self, node: &Value, precise: bool) -> bool {
        !self.eraser.failed
            && Original::video(node).is_some()
            && self.eraser.quote.as_ref().is_some_and(|quote| available(quote, node, precise))
    }

    pub(in crate::canvas) fn missing_erase_quote(&self) -> bool {
        self.eraser.failed && self.eraser.quoting.is_none()
    }

    pub(in crate::canvas) fn open_erase(&mut self, precise: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.closing || self.eraser.active.is_some() || self.studio.active() || self.viewer.is_some() {
            return;
        }
        let [id] = self.selected.as_slice() else { return };
        let Some(node) = self.node(id).filter(|_| !self.in_run(id)) else { return };
        let Some(quote) = self.eraser.quote.as_ref().filter(|quote| available(quote, node, precise)).cloned() else { return };
        let Some(video) = Original::video(node) else { return };
        let version = node["generation"]["key"].clone();
        let chosen = node["chosen"].clone();
        let Some(input) = self.playback_input(&video.url, cx) else { return };
        let time = self.playback.take_position(&video.node, &video.output, &video.url, cx);
        let asset = video.output.clone();
        let source = async move {
            let _permit = input.gate.clone().acquire_owned().await.ok()?;
            Some(input.resolve(asset).await)
        };
        let Resume { draft, sent } = self
            .eraser
            .drafts
            .remove(&(video.output.clone(), video.url.clone(), precise))
            .unwrap_or_else(|| Resume { draft: Draft::new(precise, time), sent: None });
        let dialog = cx.new(|cx| EraseDialog::from_source(self.store.clone(), video.name.clone(), source, quote, draft, cx));
        cx.subscribe_in(&dialog, window, |this, view, _: &Close, window, cx| {
            if this.current_erase(view) && !this.erasing() {
                this.dismiss_erase(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&dialog, window, move |this, view, action: &Action, window, cx| {
            if !this.current_erase(view) || this.erasing() {
                return;
            }
            match action {
                Action::Confirm => this.confirm_erase(cx),
                Action::Retry => {
                    this.dismiss_erase(window, cx);
                    this.fetch_erase_quote(cx);
                    this.open_erase(precise, window, cx);
                }
            }
        })
        .detach();
        self.flush_inspector(cx);
        self.pause_cut(cx);
        self.panel = None;
        self.anchor = None;
        self.eraser.active = Some(Editor { board: self.board.clone(), video, version, chosen, precise, dialog, sent });
        self.store.update(cx, |store, cx| store.load_profile(cx));
        cx.notify();
    }

    /// 擦除窗口的请求正在提交
    fn erasing(&self) -> bool {
        self.eraser.active.as_ref().is_some_and(|editor| self.slots.held(&editor.video.node, Op::Erase))
    }

    fn current_erase(&self, view: &Entity<EraseDialog>) -> bool {
        self.eraser.active.as_ref().is_some_and(|editor| editor.dialog == *view)
    }

    fn dismiss_erase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.eraser.active.take().filter(|editor| editor.valid(self)) {
            let key = (editor.video.output, editor.video.url, editor.precise);
            self.eraser.drafts.insert(key, Resume { draft: editor.dialog.read(cx).draft(), sent: editor.sent });
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::canvas) fn erase_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.owner()
            && self.eraser.quote.is_none()
            && self.eraser.quoting.is_none()
            && !self.eraser.failed
            && let [id] = self.selected.as_slice()
            && self.node(id).is_some_and(|node| layout::output_ready(output(node)) && Original::video(node).is_some())
        {
            self.fetch_erase_quote(cx);
        }
        let editor = self.eraser.active.as_ref()?;
        if !self.erasing() && !editor.valid(self) {
            self.eraser.active = None;
            if self.owner() {
                toast::error(cx, t("canvas.history.changed"));
            }
            return None;
        }
        Some(editor.dialog.clone().into_any_element())
    }
}
