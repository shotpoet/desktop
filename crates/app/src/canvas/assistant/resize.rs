//! 画布助手共用展开状态和宽度。拖动时采用当前可见宽度，松开后保存

use super::*;

const DEFAULT_WIDTH: f32 = 380.;
const MIN_WIDTH: f32 = 320.;
const MAX_WIDTH: f32 = 640.;
const CANVAS_MIN: f32 = 320.;

#[derive(Clone, Copy)]
struct Resize {
    x: f32,
    start: f32,
    width: f32,
}

impl Resize {
    fn at(self, x: Pixels) -> f32 {
        (self.start + f32::from(x) - self.x).round().clamp(MIN_WIDTH, MAX_WIDTH)
    }
}

pub(super) struct Layout {
    pub(super) restore: Option<bool>,
    /// 发送方式：为真时 ⇧↩ 或 ⌘↩ 发送、↩ 换行，否则 ↩ 发送、⇧↩ 换行
    pub(super) modifier: bool,
    width: f32,
    drag: Option<Resize>,
}

impl Default for Layout {
    fn default() -> Self {
        let state: Value = std::fs::read(Self::file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let width = state["width"].as_f64().map_or(DEFAULT_WIDTH, |w| (w as f32).round().clamp(MIN_WIDTH, MAX_WIDTH));
        Self { restore: Some(state["collapsed"] == false), modifier: state["sendKey"] == "modifier", width, drag: None }
    }
}

impl Layout {
    fn file() -> std::path::PathBuf {
        shotpoet_core::paths::data_dir().join("canvas-chat.json")
    }

    pub(super) fn save(&self, open: bool) {
        let file = Self::file();
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let key = if self.modifier { "modifier" } else { "enter" };
        let state = json!({ "width": self.width, "collapsed": !open, "sendKey": key });
        let _ = std::fs::write(file, state.to_string());
    }

    pub(super) fn width(&self, viewport: f32, inspector: f32) -> f32 {
        let requested = self.drag.map_or(self.width, |drag| drag.width);
        requested.min((viewport - inspector - CANVAS_MIN).max(MIN_WIDTH))
    }
}

impl Canvas {
    pub(in crate::canvas) fn toggle_assistant(&mut self, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) {
            return;
        }
        self.chat_open = !self.chat_open;
        self.cancel_chat_resize();
        self.assistant.layout.save(self.chat_open);
        if self.chat_open {
            self.ensure_chat_files(cx);
        } else {
            self.assistant.pause_current_queue();
        }
        cx.notify();
    }

    pub(in crate::canvas) fn cancel_chat_resize(&mut self) {
        self.assistant.layout.drag = None;
    }

    pub(super) fn chat_grip(&self, width: f32, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        div()
            .id("canvas-chat-resize")
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(6.))
            .occlude()
            .cursor_ew_resize()
            .hover(|d| d.bg(p.alpha2))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let layout = &mut this.assistant.layout;
                    if e.click_count == 2 {
                        layout.width = DEFAULT_WIDTH;
                        layout.drag = None;
                        layout.save(true);
                    } else {
                        layout.drag = Some(Resize { x: e.position.x.into(), start: width, width });
                    }
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn finish_chat_resize(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let layout = &mut self.assistant.layout;
        let Some(drag) = layout.drag.take() else { return };
        if f32::from(event.position.x) != drag.x {
            layout.width = drag.at(event.position.x);
            layout.save(true);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::canvas) fn resize_chat(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.assistant.layout.drag?;
        Some(
            div()
                .id("canvas-chat-drag")
                .absolute()
                .inset_0()
                .occlude()
                .cursor_ew_resize()
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if let Some(drag) = &mut this.assistant.layout.drag {
                        drag.width = drag.at(e.position.x);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_chat_resize))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_chat_resize))
                .into_any_element(),
        )
    }
}
