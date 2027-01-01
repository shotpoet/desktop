//! 段落视频的播放器：用 `shotpoet_player` 解码与出声，画面转成 GPUI 的图片显示；暂停时中央为播放键，悬停时底部为播放条

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_player::{Frame, Player, PlayerState, Source};

use super::fit::Measure;
use super::kit::{alpha, over};
use super::logic::clock;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

/// 画面转成 GPUI 的 BGRA 图片，在后台线程里完成
pub(crate) fn render_image(frame: &Frame) -> Arc<RenderImage> {
    let mut data = frame.rgba().to_vec();

    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, data).expect("frame size matches");

    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

pub struct ShotPlayer {
    source: Source,
    poster: Option<ImageSource>,
    ratio: f32,
    player: Option<Arc<Player>>,
    opening: bool,
    failed: bool,
    first: Option<Arc<RenderImage>>,
    frame: Option<Arc<RenderImage>>,
    last_time: f64,
    playing: bool,
    position: f64,
    duration: f64,
    muted: bool,
    volume: f32,
    hovered: bool,
    seeking: Option<f64>,
    volume_open: bool,
    measure: Measure,
    bar: Measure,
    ticking: bool,
    preview: Option<(f64, bool)>,
}

impl ShotPlayer {
    pub fn new(source: Source, poster: Option<ImageSource>, ratio: f32, duration: f64, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            source: source.clone(),
            poster: poster.clone(),
            ratio,
            player: None,
            opening: false,
            failed: false,
            first: None,
            frame: None,
            last_time: -1.0,
            playing: false,
            position: 0.0,
            duration,
            muted: false,
            volume: 1.0,
            hovered: false,
            seeking: None,
            volume_open: false,
            measure: Measure::default(),
            bar: Measure::default(),
            ticking: false,
            preview: None,
        };

        // 没有封面的视频（上传的文件）显示第一帧
        if poster.is_none() {
            cx.spawn(async move |this, cx| {
                let frame = cx
                    .background_executor()
                    .spawn(async move { shotpoet_player::frame_at(&source, 0.1, 960).ok().map(|frame| render_image(&frame)) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.first = frame;
                    cx.notify();
                });
            })
            .detach();
        }

        let _ = &mut this;

        this
    }

    pub fn set_poster(&mut self, poster: Option<ImageSource>, ratio: f32, cx: &mut Context<Self>) {
        self.poster = poster;

        if (self.ratio - ratio).abs() > f32::EPSILON {
            self.ratio = ratio;
        }

        cx.notify();
    }

    /// 首次播放时才打开播放器，之后复用
    fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.player.clone() else {
            self.open(cx);
            return;
        };

        if player.is_playing() {
            player.pause();
            self.playing = false;
        } else {
            player.play();
            self.playing = true;
            self.start_ticking(cx);
        }

        cx.notify();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if self.opening {
            return;
        }

        self.opening = true;
        self.failed = false;
        let source = self.source.clone();
        let task = shotpoet_player::spawn(move || Player::open(source));

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.opening = false;

                match result {
                    Ok(player) => {
                        player.set_volume(this.volume);
                        player.set_muted(this.muted);
                        this.duration = player.duration();
                        if let Some((time, play)) = this.preview.take() {
                            this.player = Some(Arc::new(player));
                            this.preview_at(time, play, cx);
                        } else {
                            player.play();
                            this.player = Some(Arc::new(player));
                            this.playing = true;
                            this.start_ticking(cx);
                        }
                    }
                    Err(_) => this.failed = true,
                }

                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn preview_frame(&self) -> (Option<Arc<RenderImage>>, bool) {
        (self.frame.clone(), self.failed)
    }

    pub(crate) fn transport(&self) -> (f64, f64, bool) {
        (self.seeking.unwrap_or(self.position), self.duration, self.playing)
    }

    /// 预览指定时刻，暂停时等待对应的画面解码完成
    pub(crate) fn preview_at(&mut self, time: f64, play: bool, cx: &mut Context<Self>) {
        self.position = time;
        let Some(player) = &self.player else {
            self.preview = Some((time, play));
            self.open(cx);
            return;
        };
        let mut frames = player.frames();
        if !play {
            player.pause();
        }
        player.seek(time);
        self.playing = play;
        if play {
            player.play();
        } else {
            cx.spawn(async move |this, cx| {
                if frames.changed().await.is_ok() {
                    let _ = this.update(cx, |this, cx| this.start_ticking(cx));
                }
            })
            .detach();
        }
        self.start_ticking(cx);
        cx.notify();
    }

    /// 播放期间按帧率轮询播放器的位置与画面
    fn start_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }

        self.ticking = true;

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;

                let Ok(snapshot) = this.update(cx, |this, _| {
                    let player = this.player.clone()?;

                    Some((player.clone(), player.frame(), this.last_time))
                }) else {
                    break;
                };

                let Some((player, frame, last)) = snapshot else {
                    let _ = this.update(cx, |this, _| this.ticking = false);
                    break;
                };

                let state = player.state();
                let position = player.position();
                let image = match frame.filter(|frame| (frame.time - last).abs() > 1e-6) {
                    Some(frame) => {
                        let time = frame.time;
                        let image = cx.background_executor().spawn(async move { render_image(&frame) }).await;

                        Some((time, image))
                    }
                    None => None,
                };

                let keep = this
                    .update(cx, |this, cx| {
                        if let Some((time, image)) = image {
                            this.last_time = time;
                            if let Some(old) = this.frame.replace(image) {
                                cx.defer(move |cx| {
                                    let _ =
                                        cx.windows().first().map(|window| window.update(cx, |_, window, _| window.drop_image(old).ok()));
                                });
                            }
                        }

                        if this.seeking.is_none() {
                            this.position = position;
                        }
                        this.playing = state == PlayerState::Playing;

                        if !this.playing && this.seeking.is_none() {
                            this.ticking = false;
                        }

                        cx.notify();

                        this.ticking
                    })
                    .unwrap_or(false);

                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn seek_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let time = (fraction.clamp(0., 1.) as f64) * self.duration;

        self.seeking = Some(time);
        self.position = time;

        if let Some(player) = &self.player {
            player.seek(time);
        }

        self.start_ticking(cx);
        cx.notify();
    }

    fn set_volume(&mut self, value: f32) {
        self.volume = value;
        self.muted = value == 0.0;

        if let Some(player) = &self.player {
            player.set_volume(value);
            player.set_muted(self.muted);
        }
    }

    pub(crate) fn toggle_mute(&mut self) {
        self.muted = !self.muted;

        if !self.muted && self.volume == 0.0 {
            self.volume = 1.0;
        }

        if let Some(player) = &self.player {
            player.set_volume(self.volume);
            player.set_muted(self.muted);
        }
    }

    /// 播放条里的进度条：点击跳转，按住拖动
    fn seek_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let current = self.seeking.unwrap_or(self.position);
        let fraction = if self.duration > 0.0 { (current / self.duration).min(1.0) as f32 } else { 0.0 };
        let dragging = self.seeking.is_some();
        let measure = self.bar.clone();
        let entity = cx.entity_id();
        let at = {
            let measure = measure.clone();
            move |x: Pixels, origin: Pixels| -> f32 {
                let width = f32::from(measure.size().width).max(1.0);

                (f32::from(x - origin) / width).clamp(0., 1.)
            }
        };
        let origin = Rc::new(std::cell::Cell::new(px(0.)));
        let track_origin = origin.clone();

        div()
            .id("shot-seek")
            .relative()
            .h(px(32.))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .cursor_pointer()
            .child(self.bar.element(entity))
            .child(canvas(move |bounds, _, _| track_origin.set(bounds.origin.x), |_, _, _, _| {}).absolute().size_full())
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(if dragging { 6. } else { 4. }))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(alpha(p.on_image, 0.25))
                    .child(div().absolute().top_0().left_0().h_full().rounded_full().bg(p.on_image).w(relative(fraction))),
            )
            .on_mouse_down(MouseButton::Left, {
                let at = at.clone();
                let origin = origin.clone();

                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.seek_to(at(event.position.x, origin.get()), cx);
                })
            })
            .on_mouse_move({
                let at = at.clone();
                let origin = origin.clone();

                cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if this.seeking.is_some() && event.dragging() {
                        this.seek_to(at(event.position.x, origin.get()), cx);
                    }
                })
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.seeking = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.seeking = None;
                    cx.notify();
                }),
            )
    }
}

use std::rc::Rc;

impl Render for ShotPlayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let entity = cx.entity_id();
        let fit = self.measure.fit(self.ratio);
        let box_width = f32::from(fit.width);
        let dragging = self.seeking.is_some();
        let controls = self.hovered || dragging || self.volume_open || !self.playing;
        let current = self.seeking.unwrap_or(self.position);
        let image = self
            .frame
            .clone()
            .map(ImageSource::Render)
            .or_else(|| self.first.clone().map(ImageSource::Render))
            .or_else(|| self.poster.clone());
        let icon_color = p.on_image;
        let button = |id: &'static str| {
            div()
                .id(id)
                .w(px(32.))
                .h(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .cursor_pointer()
                .wash(Rgba { r: 1., g: 1., b: 1., a: 0.12 })
        };
        let volume_value = if self.muted { 0.0 } else { self.volume };

        let video = div()
            .id("shot-video")
            .relative()
            .w(fit.width)
            .h(fit.height)
            .flex_none()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(p.surface_hover)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .when_some(image, |el, source| el.child(img(source).size_full().object_fit(ObjectFit::Contain)))
            .child(div().id("shot-surface").absolute().inset_0().cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.toggle(cx))))
            .when(!self.playing && !dragging, |el| {
                el.child(
                    div()
                        .id("shot-play")
                        .absolute()
                        .top(px(f32::from(fit.height) / 2. - 24.))
                        .left(px(box_width / 2. - 24.))
                        .w(px(48.))
                        .h(px(48.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(p.overlay_image)
                        .cursor_pointer()
                        .hover(|el| el.opacity(0.9))
                        .child(icon("play", 20, icon_color))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
                )
            })
            .child(
                div()
                    .id("shot-controls")
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(40.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(Rgba { r: 0., g: 0., b: 0., a: 0. }, 0.),
                        linear_color_stop(Rgba { r: 0., g: 0., b: 0., a: 0.5 }, 1.),
                    ))
                    .child(
                        button("shot-toggle")
                            .child(icon(if self.playing { "pause" } else { "play" }, 20, icon_color))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
                    )
                    .child(self.seek_bar(cx))
                    .when(box_width >= 280., |row| {
                        row.child(div().flex_none().t_caption().text_color(p.on_image).child(format!(
                            "{} / {}",
                            clock(current),
                            clock(self.duration)
                        )))
                    })
                    .child(
                        div()
                            .id("shot-volume")
                            .relative()
                            .flex_none()
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.volume_open = *hovered;
                                cx.notify();
                            }))
                            .child(
                                button("shot-mute")
                                    .opacity(if self.muted { 0.48 } else { 1. })
                                    .child(icon("sound", 20, icon_color))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_mute();
                                        cx.notify();
                                    })),
                            )
                            .when(self.volume_open, |el| {
                                el.child(
                                    div().absolute().right_0().bottom(px(32.)).w(px(144.)).pb(px(8.)).child(
                                        div()
                                            .p(px(4.))
                                            .rounded(px(12.))
                                            .bg(p.surface)
                                            .shadow(p.popover())
                                            .child(self.volume_slider(volume_value, cx)),
                                    ),
                                )
                            }),
                    )
                    .with_animation(
                        SharedString::from(format!("controls-{controls}")),
                        Animation::new(std::time::Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                        move |el, delta| el.opacity(if controls { delta } else { 1. - delta }),
                    ),
            );

        div()
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(self.measure.element(entity))
            .child(video)
            .when(self.opening, |el| {
                el.child(div().absolute().top(px(8.)).right(px(8.)).t_caption().text_color(over(p.on_image, 1., p.on_image)).child(""))
            })
    }
}

impl ShotPlayer {
    /// 音量滑块（旧界面的 `Slider`）：轨道高 40、圆角 12、`surface.hover` 底，填充段 `surface` 最小宽 28，右端是 12 宽的把手，数值在填充段左侧；放不下时移到把手右侧
    fn volume_slider(&self, value: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let track = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let capture = track.clone();
        let width = f32::from(track.get().size.width).max(128.);
        let travel = width - 32.;
        let thumb_left = 18. + travel * value;
        let text = format!("{}%", (value * 100.).round() as i32);
        let outside = 8. + text.chars().count() as f32 * 7. + 4. > thumb_left;
        let pick = move |x: Pixels, track: &std::cell::Cell<Bounds<Pixels>>| -> f32 {
            let bounds = track.get();
            let travel = f32::from(bounds.size.width) - 32.;

            if travel <= 0. {
                return 0.;
            }

            (((f32::from(x - bounds.origin.x) - 24.) / travel).clamp(0., 1.) * 20.).round() / 20.
        };

        div()
            .id("volume-slider")
            .relative()
            .w_full()
            .h(px(40.))
            .p(px(2.))
            .rounded(px(12.))
            .bg(p.surface_hover)
            .cursor(CursorStyle::ResizeLeftRight)
            .child(canvas(move |bounds, _, _| capture.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(div().h(px(36.)).w(px(width - 4. - (width - 4. - 28.) * (1. - value))).rounded(px(10.)).bg(p.surface))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(thumb_left))
                    .w(px(12.))
                    .h(px(36.))
                    .rounded_full()
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .shadow(p.thumb()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(if outside { thumb_left + 20. } else { 8. }))
                    .t_body()
                    .text_color(p.primary)
                    .whitespace_nowrap()
                    .child(text),
            )
            .on_mouse_down(MouseButton::Left, {
                let track = track.clone();

                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.set_volume(pick(event.position.x, &track));
                    cx.notify();
                })
            })
            .on_mouse_move({
                let track = track.clone();

                cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        this.set_volume(pick(event.position.x, &track));
                        cx.notify();
                    }
                })
            })
    }
}
