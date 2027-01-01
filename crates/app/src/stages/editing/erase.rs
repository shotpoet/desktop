//! 视频原片的字幕擦除与精确擦除

use std::sync::Arc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::canvas::erase::{Area, EraseQuote, Interval};
use shotpoet_editor::{Edit, Item, SourceKind, TrackKind, find_item};
use shotpoet_player::{Decoder, Size, Source};

use super::EditingStage;
use super::export::{modal, outline_button, segmented, solid_button, switch};
use super::media::render_image;
use super::timeline::format_time;
use super::widgets::Tip as _;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, material_of};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{icon, popup::BoundsCell};

mod node;
mod selection;

pub(crate) use node::{Action, Draft, Request, precise_rate};

const MAX_BOXES: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Auto,
    Areas,
    Precise,
}

pub(crate) struct EraseDialog {
    store: Entity<AppStore>,
    clip: Option<(Edit, Item, String)>,
    name: String,
    pending: bool,
    error: Option<String>,
    quote: EraseQuote,
    mode: Mode,
    decoder: Option<Decoder>,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    failed: bool,
    loading: Option<Task<()>>,
    time: f64,
    duration: f64,
    picture: BoundsCell,
    slider: BoundsCell,
    strip: BoundsCell,
    boxes: Vec<Area>,
    drawing: Option<Area>,
    ranges: Vec<Interval>,
    drag: Option<selection::Drag>,
    focus: FocusHandle,
    opened: bool,
}

pub(crate) struct Close;
impl EventEmitter<Close> for EraseDialog {}

impl EditingStage {
    pub(super) fn erase_button(&self, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let [key] = store.editing.selected.as_slice() else { return None };
        let quote = store.editing.erase_quote.as_ref()?;
        if store.canvas_board.is_none() || !quote.available || store.sources.get(key)?.kind != SourceKind::Video {
            return None;
        }
        let timeline = store.current_timeline();
        let (index, item) = find_item(&timeline, key)?;
        let track = &timeline.tracks[index];
        if track.kind != TrackKind::Video || track.locked == Some(true) || item.upload.is_none() {
            return None;
        }
        let key = key.clone();
        let busy = store.erasing_clip(item);
        Some(
            div()
                .id("cut-erase")
                .h_flex()
                .h(px(32.))
                .px(px(12.))
                .gap_2()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(p.surface_hover)
                .text_color(p.primary)
                .t_caption()
                .child(icon("clear", 16, p.primary))
                .child(t("common.eraseSubtitles"))
                .when(busy, |button| button.opacity(0.48).tip(t("common.erase.replacing")))
                .when(!busy, |button| {
                    button.cursor_pointer().hover(move |style| style.bg(p.surface_pressed)).on_click(cx.listener(move |this, _, _, cx| {
                        let stage = cx.weak_entity();
                        let key = key.clone();
                        this.store.update(cx, |store, cx| {
                            store.editing.playing = false;
                            store.ensure_canvas_edit(
                                move |_, saved, cx| {
                                    let Some((_, item)) = find_item(&saved.timeline, &key) else { return };
                                    let item = item.clone();
                                    cx.defer(move |cx| {
                                        let _ = stage.update(cx, |this, cx| {
                                            let dialog = cx.new(|cx| EraseDialog::new(this.store.clone(), saved, item, cx));
                                            cx.subscribe(&dialog, |this, _, _: &Close, cx| {
                                                this.erase = None;
                                                cx.notify();
                                            })
                                            .detach();
                                            this.erase = Some(dialog);
                                            cx.notify();
                                        });
                                    });
                                },
                                cx,
                            );
                            cx.notify();
                        });
                    }))
                })
                .into_any_element(),
        )
    }

    pub(super) fn erase_view(&self, _cx: &Context<Self>) -> Option<AnyElement> {
        self.erase.clone().map(|dialog| dialog.into_any_element())
    }
}

impl EraseDialog {
    fn new(store: Entity<AppStore>, edit: Edit, item: Item, cx: &mut Context<Self>) -> Self {
        let state = store.read(cx);
        let quote = state.editing.erase_quote.clone().expect("erase quote");
        let material = state.board.as_ref().and_then(|board| material_of(board, &item));
        let video = state.clip_video(&item).unwrap_or_default();
        let materials = state.materials();
        let source = async move {
            let path = shotpoet_core::spawn(async move { materials?.file_of(&material?).await }).await.ok().flatten()?;
            Some(Source::path(path))
        };
        let name = item.upload.clone().unwrap_or_default();
        let mut dialog = Self::from_source(store, name, source, quote, Draft::new(false, 0.), cx);
        dialog.clip = Some((edit, item, video));
        dialog
    }

    pub(crate) fn from_source(
        store: Entity<AppStore>,
        name: String,
        source: impl Future<Output = Option<Source>> + 'static,
        quote: EraseQuote,
        draft: Draft,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.spawn(async move |this, cx| {
            let decoder =
                if let Some(source) = source.await { shotpoet_player::spawn(move || Decoder::open(source)).await.ok() } else { None };
            let _ = this.update(cx, |this, cx| {
                if let Some(decoder) = decoder.filter(|decoder| decoder.info().duration.is_finite() && decoder.info().duration > 0.) {
                    this.duration = decoder.info().duration;
                    this.decoder = Some(decoder);
                    this.seek(this.time, cx);
                } else {
                    this.failed = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.on_release(|this, cx| {
            for image in this.image.take().into_iter().chain(this.stale.drain(..)) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            store,
            clip: None,
            name,
            pending: false,
            error: None,
            quote,
            mode: draft.mode,
            decoder: None,
            image: None,
            stale: vec![],
            failed: false,
            loading: None,
            time: draft.time,
            duration: 0.0,
            picture: BoundsCell::default(),
            slider: BoundsCell::default(),
            strip: BoundsCell::default(),
            boxes: draft.boxes,
            drawing: None,
            ranges: draft.ranges,
            drag: None,
            focus: cx.focus_handle(),
            opened: false,
        }
    }

    fn seek(&mut self, time: f64, cx: &mut Context<Self>) {
        let Some(decoder) = self.decoder.as_ref() else { return };
        self.time = time.clamp(0., self.duration);
        let pending = decoder.request(self.time.min((self.duration - 0.001).max(0.)), Size::MaxEdge(1280));
        self.loading = Some(cx.spawn(async move |this, cx| {
            let image = pending.await.ok().as_ref().and_then(render_image);
            let _ = this.update(cx, |this, cx| {
                this.failed = image.is_none();
                if let Some(image) = image
                    && let Some(old) = this.image.replace(image)
                {
                    this.stale.push(old);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn rate(&self) -> i64 {
        if self.mode != Mode::Precise {
            return if self.quote.available { self.quote.credits_per_minute } else { 0 };
        }
        let Some(info) = self.decoder.as_ref().map(Decoder::info) else { return 0 };
        let edge = info.width.min(info.height);
        precise_rate(&self.quote, edge)
    }
}

impl Render for EraseDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.opened {
            self.focus.focus(window, cx);
            self.opened = true;
        }
        for image in self.stale.drain(..) {
            cx.drop_image(image, Some(window));
        }
        let p = cx.theme();
        let entity = cx.entity();
        let mut options =
            vec![(t("common.erase.auto"), self.mode == Mode::Auto, false), (t("common.erase.areas"), self.mode == Mode::Areas, false)];
        if self.clip.is_some() && self.quote.precise.iter().any(|tier| tier.credits_per_minute > 0) {
            options.push((t("common.erasePrecise"), self.mode == Mode::Precise, false));
        }
        let modes = segmented("erase-mode", p, options, {
            let entity = entity.clone();
            move |index, _, cx| {
                entity.update(cx, |this, cx| {
                    this.mode = [Mode::Auto, Mode::Areas, Mode::Precise][index];
                    this.error = None;
                    this.drag = None;
                    this.drawing = None;
                    cx.notify();
                })
            }
        });
        let precise = self.mode == Mode::Precise;
        let precise_only = precise && self.clip.is_none();
        let rate = self.rate();
        let credits = self.credits();
        let ready = self.ready(cx);
        let issue = self.issue(cx).or_else(|| self.error.clone());
        let retry = self.clip.is_none() && !self.pending && issue.is_some() && !ready;
        let hint = match self.mode {
            Mode::Auto => "common.erase.autoHint",
            Mode::Areas => "common.erase.areasHint",
            Mode::Precise => "common.erase.preciseHint",
        };
        let aspect =
            self.decoder.as_ref().map_or(16. / 9., |decoder| decoder.info().width.max(1) as f32 / decoder.info().height.max(1) as f32);
        let size = window.viewport_size();
        let width = 576_f32.min(f32::from(size.width) - 96.).min(f32::from(size.height) * 0.5 * aspect).max(1.);
        let body = div()
            .relative()
            .v_flex()
            .track_focus(&self.focus)
            .key_context("EraseDialog")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                cx.stop_propagation();
                if this.pending {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => this.dismiss(cx),
                    "left" => this.seek(this.time - 0.05, cx),
                    "right" => this.seek(this.time + 0.05, cx),
                    _ => {}
                }
            }))
            .child(self.capture(cx))
            .child(div().t_title().child(t(if precise_only { "common.erasePrecise" } else { "common.eraseSubtitles" })))
            .when(!precise_only, |body| body.child(div().mt_5().child(modes)))
            .child(div().mt_3().t_caption().text_color(p.secondary).child(t_with(hint, &[("count", MAX_BOXES.to_string())])))
            .child(div().t_caption().text_color(p.tertiary).child(t("common.erase.rights")))
            .child(div().mt_3().h_flex().justify_center().child(self.picture_view(width, width / aspect, p, cx)))
            .child(self.time_slider(p, cx))
            .when(precise && self.duration >= 1., |body| body.child(self.ranges_view(p, cx)))
            .when_some(issue, |body, error| body.child(div().mt_2().text_color(p.warning).t_caption().child(error)))
            .child(
                div()
                    .mt_6()
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(self.duration > 0. && rate > 0, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .h_flex()
                                .items_center()
                                .gap_1()
                                .t_body()
                                .text_color(p.secondary)
                                .child(icon("credit-solid", 16, p.secondary))
                                .child(t_with("common.erase.cost", &[("count", credits.to_string())])),
                        )
                    })
                    .when(retry, |row| {
                        row.child(
                            outline_button("erase-retry", p, t("common.retry"), false)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Action::Retry))),
                        )
                    })
                    .child(
                        outline_button("erase-cancel", p, t("common.cancel"), self.pending)
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                    )
                    .child(
                        solid_button(
                            "erase-confirm",
                            p,
                            t(if self.pending { "canvasErase.submitting" } else { "common.erase.confirm" }),
                            !ready,
                        )
                        .when(ready, |button| button.on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))),
                    ),
            )
            .when(self.pending, |body| body.child(div().absolute().inset_0().occlude()));
        modal(window, p, 640., 20., 32., body, move |_, cx| entity.update(cx, |this, cx| this.dismiss(cx)))
    }
}
