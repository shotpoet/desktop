//! 以剪辑工作区为原点转发鼠标、键盘、文件拖放和输入法事件

use super::*;
use shotpoet_engine::studio::{Button, Cursor, Key, Point as LocalPoint};
use std::ops::Range;

fn cursor(kind: Cursor) -> CursorStyle {
    match kind {
        Cursor::Pointer => CursorStyle::PointingHand,
        Cursor::Text => CursorStyle::IBeam,
        Cursor::Grab => CursorStyle::OpenHand,
        Cursor::Grabbing | Cursor::Move => CursorStyle::ClosedHand,
        Cursor::Crosshair => CursorStyle::Crosshair,
        Cursor::NoDrop | Cursor::NotAllowed => CursorStyle::OperationNotAllowed,
        Cursor::EResize | Cursor::WResize | Cursor::EwResize | Cursor::ColResize => CursorStyle::ResizeLeftRight,
        Cursor::NResize | Cursor::SResize | Cursor::NsResize | Cursor::RowResize => CursorStyle::ResizeUpDown,
        Cursor::NwResize | Cursor::SeResize | Cursor::NwseResize => CursorStyle::ResizeUpLeftDownRight,
        Cursor::NeResize | Cursor::SwResize | Cursor::NeswResize => CursorStyle::ResizeUpRightDownLeft,
        _ => CursorStyle::Arrow,
    }
}

fn key_text(key: &Keystroke) -> Option<String> {
    let code = match key.key.as_str() {
        "escape" => Key::Escape,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "enter" | "return" => Key::Return,
        "tab" => Key::Tab,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "insert" => Key::Insert,
        "left" => Key::LeftArrow,
        "right" => Key::RightArrow,
        "up" => Key::UpArrow,
        "down" => Key::DownArrow,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => return key.key_char.clone().or_else(|| (key.key.chars().count() == 1).then(|| key.key.clone())),
    };
    Some(char::from(code).to_string())
}

impl Studio {
    pub(super) fn send(&self, event: Event) {
        if let Some(editor) = &self.editor {
            editor.dispatch(event);
        }
    }

    fn local(&self, position: Point<Pixels>) -> LocalPoint {
        let origin = self.bounds.get().origin;
        LocalPoint::new((position.x - origin.x).into(), (position.y - origin.y).into())
    }

    pub(super) fn modifiers(&mut self, next: Modifiers) {
        let last = self.modifiers;
        self.modifiers = next;
        let (ctrl, meta) = if cfg!(target_os = "macos") { (Key::Meta, Key::Control) } else { (Key::Control, Key::Meta) };
        for (key, was, now) in [
            (Key::Shift, last.shift, next.shift),
            (Key::Alt, last.alt, next.alt),
            (ctrl, last.control, next.control),
            (meta, last.platform, next.platform),
        ] {
            if was != now {
                self.send(if now { Event::KeyPressed { text: key.into() } } else { Event::KeyReleased { text: key.into() } });
            }
        }
    }

    fn key(&mut self, key: &Keystroke, down: bool, repeat: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            return;
        }
        if self.projects.is_some() || self.library.visible {
            if down {
                if self.projects.is_some() {
                    self.picker_key(&key.key, window, cx);
                } else {
                    self.library_key(&key.key, repeat, cx);
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.cut.is_none() && key.modifiers.secondary(cx) && key.key.eq_ignore_ascii_case("n") {
            if down && !repeat {
                self.switch_project(None, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        self.modifiers(key.modifiers);
        let Some(text) = key_text(key) else { return };
        let Some(editor) = &self.editor else { return };
        if down && key.key.eq_ignore_ascii_case("v") && key.modifiers.secondary(cx) {
            editor.set_clipboard(cx.read_from_clipboard().and_then(|item| item.text()));
        }
        if editor.input().is_some()
            && !key.modifiers.control
            && !key.modifiers.platform
            && (key.key == "space" || key.key.chars().count() == 1)
        {
            return;
        }
        let text = text.into();
        self.send(if !down {
            Event::KeyReleased { text }
        } else if repeat {
            Event::KeyPressRepeated { text }
        } else {
            Event::KeyPressed { text }
        });
        cx.stop_propagation();
    }

    pub(super) fn surface(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let bounds = self.bounds.clone();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let mut view = div()
            .id("studio-surface")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("Studio")
            .cursor(cursor(self.editor.as_ref().unwrap().cursor()))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(&e.keystroke, true, e.is_held, window, cx)))
            .on_key_up(cx.listener(|this, e: &KeyUpEvent, window, cx| this.key(&e.keystroke, false, false, window, cx)))
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, _| this.modifiers(e.modifiers)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.modifiers(e.modifiers);
                this.send(Event::PointerMoved { position: this.local(e.position) });
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.modifiers(e.modifiers);
                let delta = e.delta.pixel_delta(px(32.));
                this.send(Event::PointerScrolled { position: this.local(e.position), delta_x: delta.x.into(), delta_y: delta.y.into() });
                cx.stop_propagation();
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, _| {
                if !inside && this.pressed.is_none() {
                    this.send(Event::PointerExited);
                }
            }))
            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                if let Some(editor) = &this.editor {
                    editor.import(files.paths().to_vec());
                }
                cx.stop_propagation();
            }));
        #[cfg(target_os = "macos")]
        {
            view = view.on_action(cx.listener(|this, _: &crate::platform::menu::NewProject, window, cx| {
                if this.cut.is_none() && this.form.is_none() && !this.library.visible {
                    this.switch_project(None, window, cx);
                }
                cx.stop_propagation();
            }));
        }
        for (mouse, button) in
            [(MouseButton::Left, Button::Left), (MouseButton::Right, Button::Right), (MouseButton::Middle, Button::Middle)]
        {
            let release = move |this: &mut Self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                if this.pressed != Some(mouse) {
                    return;
                }
                this.pressed = None;
                this.modifiers(e.modifiers);
                this.send(Event::PointerReleased { position: this.local(e.position), button });
                cx.stop_propagation();
            };
            view = view
                .on_mouse_down(
                    mouse,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.pressed = Some(mouse);
                        this.modifiers(e.modifiers);
                        this.send(Event::PointerPressed { position: this.local(e.position), button });
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_up(mouse, cx.listener(release))
                .on_mouse_up_out(mouse, cx.listener(release));
        }

        view.when(self.image.is_none(), |d| {
            d.child(
                div().absolute().inset_0().v_flex().child(self.loading_bar(window, cx)).child(
                    div()
                        .flex_1()
                        .h_flex()
                        .gap_2()
                        .items_center()
                        .justify_center()
                        .text_color(cx.theme().secondary)
                        .child(super::spinner(cx.theme()))
                        .child(t("studio.preparing")),
                ),
            )
        })
        .when_some(self.image.clone(), |d, image| d.child(img(image).absolute().inset_0().size_full().object_fit(ObjectFit::Fill)))
        .child(
            canvas(
                |_, _, _| (),
                move |rect, _, window, cx| {
                    bounds.set(rect);
                    if entity.read(cx).input().is_some() {
                        window.handle_input(&focus, ElementInputHandler::new(rect, entity), cx);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .into_any_element()
    }

    fn input(&self) -> Option<studio::InputMethod> {
        if self.library.visible || self.projects.is_some() || self.form.is_some() {
            return None;
        }
        self.editor.as_ref()?.input()
    }
}

fn utf16(text: &str, offset: usize) -> usize {
    text.get(..offset).unwrap_or(text).encode_utf16().count()
}

fn byte(text: &str, offset: usize) -> i32 {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > offset {
            return index as i32;
        }
    }
    text.len() as i32
}

impl EntityInputHandler for Studio {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let info = self.input()?;
        let mut text = info.text.to_string();
        if !info.preedit_text.is_empty() && text.is_char_boundary(info.preedit_offset) {
            text.insert_str(info.preedit_offset, &info.preedit_text);
        }
        let flat: Vec<_> = text.encode_utf16().collect();
        let end = range.end.min(flat.len());
        let start = range.start.min(end);
        *adjusted = Some(start..end);
        Some(String::from_utf16_lossy(&flat[start..end]))
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let info = self.input()?;
        let a = utf16(&info.text, info.anchor_position.unwrap_or(info.cursor_position));
        let b = utf16(&info.text, info.cursor_position);
        Some(UTF16Selection { range: a.min(b)..a.max(b), reversed: a > b })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let info = self.input()?;
        let start = utf16(&info.text, info.preedit_offset);
        (!info.preedit_text.is_empty()).then(|| start..start + info.preedit_text.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.compose("", None);
        }
    }
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, _: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.commit(text);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.editor {
            editor.compose(text, selected.map(|r| byte(text, r.start)..byte(text, r.end)));
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let i = self.input()?;
        Some(Bounds::new(
            bounds.origin + point(px(i.cursor_rect_origin.x), px(i.cursor_rect_origin.y)),
            size(px(i.cursor_rect_size.width.max(1.)), px(i.cursor_rect_size.height)),
        ))
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let info = self.input()?;
        Some(utf16(&info.text, info.cursor_position))
    }
}
