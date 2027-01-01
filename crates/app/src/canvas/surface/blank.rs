//! 还没有画面的节点：空卡的插画与入口、首尾帧，以及排队、生成中与失败的状态

use super::*;

/// 插画的画布尺寸
const ART: XY = (128., 120.);
/// 入口行的高度、间距与卡片边距
const ROW: f32 = 36.;
const GAP: f32 = 4.;
const EDGE: f32 = 24.;

/// 接下来接入的图片在视频草稿里的位置
pub(in crate::canvas) struct Framing {
    pub(in crate::canvas) node: String,
    /// 被替换的输入，为空时第二张图片作为尾帧
    pub(in crate::canvas) replace: Option<Value>,
}

type Run = fn(&mut Canvas, String, &mut Window, &mut Context<Canvas>);

struct Entry {
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    run: Run,
}

const fn entry(id: &'static str, icon: &'static str, label: &'static str, run: Run) -> Entry {
    Entry { id, icon, label, run }
}

fn entries(kind: &str) -> &'static [Entry] {
    const IMAGE: &[Entry] = &[
        entry("entry-edit", "picture", "desktop.canvas.entry.imageToImage", |this, id, window, cx| {
            this.add_reference(&id, false, window, cx)
        }),
        entry("entry-upscale", "picture-upscale", "desktop.canvas.entry.upscale", |this, id, window, cx| {
            this.tools.upscale_next = Some(id);
            this.start_replace(window, cx);
        }),
    ];
    const VIDEO: &[Entry] = &[
        entry("entry-frames", "picture", "desktop.canvas.entry.frames", |this, id, window, cx| this.add_reference(&id, true, window, cx)),
        entry("entry-first", "clapper", "desktop.canvas.entry.first", |this, id, window, cx| this.add_reference(&id, false, window, cx)),
    ];
    const TEXT: &[Entry] = &[
        entry("entry-write", "edit", "desktop.canvas.entry.write", |this, _, window, cx| this.focus_inspector(window, cx)),
        entry("entry-video", "clapper", "desktop.canvas.entry.textToVideo", |this, id, _, cx| this.continue_as(id, "video", None, cx)),
        entry("entry-describe", "picture", "desktop.canvas.entry.describe", |this, id, window, cx| {
            this.add_reference(&id, false, window, cx)
        }),
        entry("entry-music", "music", "desktop.canvas.entry.music", |this, id, _, cx| this.continue_as(id, "audio", Some("music"), cx)),
    ];
    const SCRIPT: &[Entry] = &[
        entry("entry-story", "scroll", "desktop.canvas.entry.story", |this, _, window, cx| this.focus_maker(window, cx)),
        entry("entry-cast", "venetian-mask", "desktop.canvas.entry.cast", |this, id, window, cx| {
            this.add_reference(&id, false, window, cx)
        }),
        entry("entry-board", "pencil", "desktop.canvas.entry.board", |this, id, _, cx| this.start_board(&id, cx)),
    ];
    const AUDIO: &[Entry] = &[entry("entry-animate", "picture", "desktop.canvas.entry.audioToVideo", |this, id, _, cx| {
        this.continue_as(id, "video", None, cx)
    })];

    match kind {
        "image" => IMAGE,
        "video" => VIDEO,
        "text" => TEXT,
        "audio" => AUDIO,
        "script" => SCRIPT,
        _ => &[],
    }
}

/// 节点类型的插画，随可用的宽高等比缩小
pub(super) fn art(kind: &str, factor: f32, p: Palette) -> Img {
    let name = match kind {
        "video" | "text" | "audio" => kind,
        "script" => "storyboard",
        _ => "image",
    };
    img(format!("illustrations/{name}-{}.webp", if p.dark { "dark" } else { "light" }))
        .w(px(ART.0 * factor))
        .h(px(ART.1 * factor))
        .flex_none()
        .object_fit(ObjectFit::Contain)
}

/// 生成时插画缓慢浮动
pub(super) fn floating(id: &str, art: Img, still: bool) -> AnyElement {
    if still {
        return art.into_any_element();
    }
    div()
        .relative()
        .child(art)
        .with_animation(
            SharedString::from(format!("blank-float-{id}")),
            Animation::new(Duration::from_millis(3600)).repeat(),
            |element, t| {
                let wave = (t * std::f32::consts::TAU).sin();
                element.top(px(3. * wave)).opacity(0.86 + 0.14 * wave)
            },
        )
        .into_any_element()
}

impl Canvas {
    /// 打开素材面板，把选中的素材接入节点。`both` 表示第二张图片作为尾帧
    fn add_reference(&mut self, id: &str, both: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_inputs(false, window, cx);
        self.tools.framing = both.then(|| Framing { node: id.to_owned(), replace: None });
    }

    /// 自己编写分镜：原位换成带一个空镜头的脚本，并打开三步弹窗
    fn start_board(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(node) = self.node(id).cloned().filter(|_| !self.read_only && self.owner()) else { return };
        let board = new_key();
        let mut next = json!({"key":board,"kind":"script","script":inspector::script::blank(),"inputs":array(&node["inputs"])});
        for field in ["order", "category", "frame"] {
            if !node[field].is_null() {
                next[field] = node[field].clone();
            }
        }
        if let Some(rect) = self.boxes.get(id).filter(|_| !self.auto) {
            next["x"] = json!(rect.x);
            next["y"] = json!(rect.y);
        }
        self.inspector.focus_new = Some(board);
        self.send_board(next, id.to_owned(), cx);
    }

    fn continue_as(&mut self, id: String, kind: &str, role: Option<&str>, cx: &mut Context<Self>) {
        self.sources = vec![id];
        self.anchor = None;
        if self.realtime() {
            self.fetch_fixed_models(cx);
        }
        self.create(kind, role, cx);
    }

    fn entry_row(&self, id: &str, item: &'static Entry, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let id = id.to_owned();
        div()
            .id(item.id)
            .w_full()
            .h(px(ROW))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(8.))
            .bg(p.background)
            .hover(|d| d.bg(p.surface_hover))
            .cursor_pointer()
            .t_body()
            .text_color(p.primary)
            .child(icon(item.icon, 20, p.primary))
            .child(div().flex_1().min_w_0().truncate().child(t(item.label)))
            .child(icon("chevron-right", 16, p.primary))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(node) = this.node(&id).cloned() else { return };
                if this.in_run(&id) || this.busy || this.closing {
                    return;
                }
                this.focus.focus(window, cx);
                this.select(vec![id.clone()], cx);
                this.bind_selected(&node, window, cx);
                (item.run)(this, id.clone(), window, cx);
                cx.notify();
            }))
    }

    /// 空卡：上方插画，下方为入口或已写的提示词
    pub(in crate::canvas) fn blank_face(
        &self,
        node: &Value,
        text: String,
        note: Option<String>,
        (w, h): XY,
        p: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let kind = media(node);
        let skipped = node["bypass"] == true;
        let framed = self.framed_radius(node).is_some();
        // 画框内写好提示词的草稿只显示等待执行
        let (text, note) = if framed && !text.is_empty() {
            (String::new(), note.or_else(|| Some(t("desktop.canvas.group.waiting"))))
        } else {
            (text, note)
        };
        let largest = if framed { 0.6 } else { 1. };
        let items =
            if self.read_only || !self.accepts_entries(node) || !text.is_empty() || note.is_some() { &[][..] } else { entries(kind) };
        let below = if items.is_empty() { 0. } else { items.len() as f32 * (ROW + GAP) - GAP + EDGE };
        let rows = !items.is_empty() && w >= 200. && h >= below + 72.;
        let lines = (!text.is_empty() && w >= 120. && h >= 132.).then(|| ((h * 0.4 / 20.).floor() as usize).clamp(1, 4));
        let caption = note.filter(|_| w >= 96. && h >= 96.);
        let foot = if rows { below } else { lines.map_or(0., |n| n as f32 * 20. + EDGE) + if caption.is_some() { 28. } else { 0. } };
        let factor = ((h - foot) / (ART.1 + 24.)).min(w / (ART.0 + 24.)).clamp(0.05, largest);

        if framed && let Some(note) = caption.clone() {
            return div()
                .size_full()
                .v_flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .child(art(kind, factor, p).when(skipped, |d| d.opacity(0.45)))
                .child(div().max_w_full().px(px(12.)).t_caption().text_color(p.tertiary).truncate().child(note))
                .into_any_element();
        }

        div()
            .size_full()
            .v_flex()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(art(kind, factor, p).when(skipped, |d| d.opacity(0.45))),
            )
            .when(rows, |d| {
                d.child(
                    div()
                        .flex_none()
                        .v_flex()
                        .gap(px(GAP))
                        .px(px(EDGE))
                        .pb(px(EDGE))
                        .children(items.iter().map(|item| self.entry_row(key(node), item, p, cx))),
                )
            })
            .when_some(lines, |d, lines| {
                d.child(
                    div().flex_none().px(px(EDGE)).pb(px(if caption.is_some() { 4. } else { EDGE })).child(
                        div()
                            .t_body()
                            .text_color(if skipped { p.disabled } else { p.secondary })
                            .when(skipped, |d| d.line_through())
                            .line_clamp(lines)
                            .text_ellipsis()
                            .child(text),
                    ),
                )
            })
            .when_some(caption, |d, note| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(EDGE))
                        .pb(px(12.))
                        .flex()
                        .justify_center()
                        .t_caption()
                        .text_color(p.tertiary)
                        .child(div().min_w_0().truncate().child(note)),
                )
            })
            .into_any_element()
    }

    fn accepts_entries(&self, node: &Value) -> bool {
        array(&node["inputs"]).is_empty() && !self.in_run(key(node))
    }

    /// 排队、生成中与失败：插画、状态，以及取消按钮或失败原因
    pub(super) fn pending_face(&self, node: &Value, (w, h): XY, p: Palette, cx: &App) -> AnyElement {
        let out = output(node);
        let id = key(node).to_owned();
        let failed = out["status"] == "failed";
        let cancelled = failed && out["error"] == "Cancelled by the user";
        let label = if cancelled {
            t("errors.agent.assetCancelled")
        } else if failed {
            t("canvas.list.status.failed")
        } else {
            t(self.generation_stage(node, out))
        };
        let reason = (failed && !cancelled).then(|| inspector::cancel::generation_error(node)).flatten();
        let cancel = (!failed && w >= 180. && h >= 200.).then(|| self.waiting_version(node)).flatten();
        let roomy = w >= 96. && h >= 96.;
        let foot = if cancel.is_some() {
            100.
        } else if roomy {
            48. + if reason.is_some() && h >= 180. { 40. } else { 0. }
        } else {
            0.
        };
        let factor = ((h - foot) / (ART.1 + 20.)).min(w / (ART.0 + 24.)).clamp(0.05, 1.);
        let color = if cancelled {
            p.tertiary
        } else if failed {
            p.warning
        } else {
            p.primary
        };

        div()
            .size_full()
            .v_flex()
            .items_center()
            .child(div().flex_1().min_h_0().flex().items_center().justify_center().child(floating(
                &id,
                art(media(node), factor, p),
                failed || cx.reduce_motion(),
            )))
            .when(roomy, |d| {
                d.child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .px(px(12.))
                        .text_size(px(15.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .truncate()
                        .child(label),
                )
                .child(div().flex_none().h(px(if cancel.is_some() { 28. } else { 8. })))
            })
            .when_some(reason.filter(|_| roomy && h >= 180.), |d, reason| {
                d.child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .px(px(EDGE))
                        .t_caption()
                        .text_color(p.secondary)
                        .text_center()
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(reason),
                )
            })
            .when(roomy && cancel.is_none(), |d| d.child(div().flex_none().h(px(16.))))
            .into_any_element()
    }

    /// 排队时卡面下方的取消按钮
    pub(super) fn cancel_waiting(&self, node: &Value, (w, h): XY, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if w < 180. || h < 200. {
            return None;
        }
        self.waiting_version(node)?;
        let id = key(node).to_owned();
        Some(
            div()
                .absolute()
                .left(px(EDGE - 1.))
                .right(px(EDGE - 1.))
                .bottom(px(EDGE - 1.))
                .child(
                    div()
                        .id("node-cancel")
                        .w_full()
                        .h(px(ROW))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .bg(p.background)
                        .hover(|d| d.bg(p.surface_hover))
                        .cursor_pointer()
                        .t_body()
                        .text_color(p.primary)
                        .child(t("desktop.canvas.entry.cancelQueue"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select(vec![id.clone()], cx);
                            this.cancel_selected(cx);
                        })),
                )
                .into_any_element(),
        )
    }

    /// 视频草稿已连好首帧与尾帧时的画面：两图并排，中间调换，下方替换与移除
    pub(super) fn frames_face(&self, node: &Value, (w, h): XY, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if media(node) != "video" || !node["draft"]["videoEdit"].is_null() {
            return None;
        }
        let inputs = self.edge_inputs(node);
        let find = |role: &str| {
            let index = inputs.iter().position(|input| input["role"] == role)?;
            let (source, out) = self.input_source(&inputs[index])?;
            let path = out["image"].as_str().or_else(|| out["file"].as_str()).or_else(|| preview(source))?;
            Some((index, self.store.read(cx).image(path)?))
        };
        let (start, end) = (find("start")?, find("end"));
        let id = key(node).to_owned();
        let tools = w >= 260. && h >= 96. && !self.read_only && !self.in_run(&id);
        let foot = if tools { 40. } else { 0. };
        let gap = if end.is_some() { if tools { 28. } else { 4. } } else { 0. };
        let count = if end.is_some() { 2. } else { 1. };
        let width = (w - gap) / count;
        let picture = |(index, image): (usize, std::sync::Arc<Image>), label: &'static str| {
            div()
                .w(px(width))
                .h_full()
                .v_flex()
                .child(
                    img(image)
                        .w_full()
                        .h(px(h - foot))
                        .flex_none()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(self.media_radius(node, (w, h)))),
                )
                .when(tools, |d| {
                    d.child(
                        div()
                            .h(px(foot))
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .child(div().flex_1().min_w_0().truncate().t_body_strong().text_color(p.primary).child(t(label)))
                            .child(self.frame_button(&id, index, false, p, cx))
                            .child(self.frame_button(&id, index, true, p, cx)),
                    )
                })
        };
        let swap = (tools && end.is_some()).then(|| {
            let id = id.clone();
            div()
                .id("frames-swap")
                .absolute()
                .left(px(width + 2.))
                .top(px((h - foot) / 2. - 12.))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .hover(|d| d.bg(p.surface_hover))
                .cursor_pointer()
                .child(icon("swap", 16, p.primary))
                .tooltip(ui::tooltip::text(t("composer.frames.swap")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.swap_frames(&id, window, cx)))
        });
        Some(
            div()
                .relative()
                .size_full()
                .h_flex()
                .gap(px(gap))
                .child(picture(start, "composer.frames.start"))
                .children(end.map(|end| picture(end, "composer.frames.end")))
                .children(swap)
                .into_any_element(),
        )
    }

    fn change_frame(&mut self, id: &str, index: usize, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.node(id).cloned() else { return };
        self.focus.focus(window, cx);
        self.select(vec![id.to_owned()], cx);
        self.bind_selected(&node, window, cx);
        if remove {
            return self.drop_input(index, window, cx);
        }
        let old = self.edge_inputs(&node).get(index).cloned();
        self.open_inputs(false, window, cx);
        self.tools.framing = Some(Framing { node: id.to_owned(), replace: old });
        cx.notify();
    }

    /// 首尾帧下方的替换与移除
    fn frame_button(&self, id: &str, index: usize, remove: bool, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let id = id.to_owned();
        div()
            .id(("frame-tool", index * 2 + remove as usize))
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .hover(|d| d.bg(p.surface_hover))
            .cursor_pointer()
            .map(|d| {
                if remove {
                    d.w(px(24.)).child(icon("close", 16, p.primary)).tooltip(ui::tooltip::text(t("desktop.canvas.frame.remove")))
                } else {
                    d.px(px(8.)).t_caption().text_color(p.primary).child(t("desktop.canvas.frame.replace"))
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.change_frame(&id, index, remove, window, cx)))
    }
}
