//! 只在当前提示词框处理候选的键盘导航和选用

use super::*;
use crate::canvas::live::action;

impl Canvas {
    pub(super) fn prompt_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(edit) = &self.inspector.active else { return false };
        let replacing = self.inspector.mentions.replace.as_ref().map(|target| target.search.clone());
        let focused = match &replacing {
            Some(search) => search.read(cx).focus_handle(cx).is_focused(window) && !search.read(cx).is_composing(),
            None => edit.editor.read(cx).focus_handle(cx).is_focused(window),
        };
        if !focused || !self.inspector.mentions.open {
            return false;
        }
        let editor = edit.editor.clone();
        let Some((range, query)) = self.prompt_query(cx) else { return false };
        if key == "enter" {
            if self.tools.enter_held {
                return true;
            }
            self.tools.enter_held = true;
        }
        let choices = self.prompt_choices(&query, cx);
        let picker = &mut self.inspector.mentions;
        let count = choices.len().min(PAGE);
        let active = picker.active.min(count.saturating_sub(1));
        match key {
            "escape" if replacing.is_some() => {
                self.inspector.mentions = Picker::default();
                editor.update(cx, |state, cx| {
                    state.set_selections(vec![(range.end..range.end, false)], cx);
                    state.focus(window, cx);
                });
            }
            "escape" => self.inspector.mentions = Picker { dismissed: Some(range.start), ..Picker::default() },
            "up" if count > 0 => picker.active = (active + count - 1) % count,
            "down" if count > 0 => picker.active = (active + 1) % count,
            "tab" | "enter" if count > 0 => self.choose_prompt_item(&choices[active], window, cx),
            "enter" => {}
            _ => return false,
        }
        cx.notify();
        true
    }

    fn show_prompt_page(&mut self, kind: &'static str, page: usize, reload: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.inspector.mentions;
        if !picker.open || picker.checking.is_some() {
            return;
        }
        picker.kind = kind;
        picker.attempt = Arc::default();
        picker.page = page;
        picker.active = 0;
        if let Some(target) = &picker.replace {
            target.search.clone().update(cx, |search, cx| search.focus(window, cx));
        } else if let Some(edit) = &self.inspector.active {
            edit.editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        if reload {
            if kind.is_empty() {
                self.load_prompt_catalog(cx);
            } else {
                self.fetch_resources(cx);
            }
        }
        self.load_prompt_images(cx);
        cx.notify();
    }

    pub(in crate::canvas::inspector) fn prompt_picker(&self, p: Palette, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let picker = &self.inspector.mentions;
        if !picker.open {
            return None;
        }
        let (_, query) = self.prompt_query(cx)?;
        let owner = self.can_import(cx);
        let choices = self.prompt_choices(&query, cx);
        let kind = picker.kind;
        let page = picker.page;
        let mut tabs = div().h_flex().items_center().gap(px(2.));
        for (tab, label) in
            [("", "canvas.mention.thisCanvas"), ("image", "common.image"), ("video", "common.video"), ("audio", "common.audio")]
        {
            if !tab.is_empty() && (!owner || !self.prompt_accepts(tab, cx)) {
                continue;
            }
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("prompt-tab-{tab}")))
                    .min_w_0()
                    .px(px(5.))
                    .py(px(3.))
                    .t_caption()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(tab == kind, |d| d.bg(p.surface).text_color(p.accent))
                    .hover(move |d| d.bg(p.surface_hover))
                    .child(div().truncate().child(t(label)))
                    .on_click(cx.listener(move |this, _, window, cx| this.show_prompt_page(tab, 0, !tab.is_empty(), window, cx))),
            );
        }
        tabs = tabs.child(div().flex_1());
        if owner {
            tabs = tabs.child(
                action("prompt-refresh", "sync", "canvasLibrary.refresh", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.show_prompt_page(kind, 0, true, window, cx))),
            );
        }
        if page > 0 {
            tabs = tabs.child(
                action("prompt-prev", "chevron-left", "common.previous", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.show_prompt_page(kind, page - 1, false, window, cx))),
            );
        }
        if choices.len() > PAGE {
            tabs = tabs.child(
                action("prompt-next", "chevron-right", "common.next", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.show_prompt_page(kind, page + 1, false, window, cx))),
            );
        }
        let status = if picker.checking.is_some() {
            Some("canvas.addTo.loading")
        } else if !kind.is_empty() {
            self.library.reference_status()
        } else if picker.loading.is_some() {
            Some("canvas.addTo.loading")
        } else {
            picker.catalog.failed.then_some("canvasAgent.composer.loadFailed")
        };
        let status = status.or_else(|| choices.is_empty().then_some("canvas.mention.none"));
        let active = picker.active.min(choices.len().min(PAGE).saturating_sub(1));
        let rows = choices.into_iter().take(PAGE).enumerate().map(|(i, choice)| {
            let icon_name = match (&choice.entry["media"], &choice.entry["role"]) {
                (kind, role) if kind == "video" || role == "video" => "type-video",
                (kind, role) if kind == "audio" || role == "audio" => "music",
                _ => "type-image",
            };
            let thumb = if let Some(image) = choice.cover.as_deref().and_then(|path| self.store.read(cx).image(path)) {
                img(image).size(px(22.)).rounded(px(5.)).object_fit(ObjectFit::Cover).into_any_element()
            } else {
                icon(icon_name, 16, p.secondary).into_any_element()
            };
            div()
                .id(("prompt-item", i))
                .h_flex()
                .items_center()
                .gap(px(7.))
                .px(px(6.))
                .py(px(3.))
                .t_caption()
                .rounded(px(8.))
                .when(i == active, |d| d.bg(p.surface).text_color(p.accent))
                .hover(move |d| d.bg(p.surface_hover))
                .cursor_pointer()
                .child(thumb)
                .child(div().min_w_0().truncate().child(choice.label.clone()))
                .on_click(cx.listener(move |this, _, window, cx| this.choose_prompt_item(&choice, window, cx)))
        });
        Some(
            div()
                .v_flex()
                .gap(px(3.))
                .bg(p.background)
                .rounded(px(10.))
                .p(px(4.))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .children(picker.replace.as_ref().map(|target| field::input(&target.search, window, cx)))
                .child(tabs)
                .when_some(status, |d, label| d.child(div().px(px(5.)).t_caption().text_color(p.secondary).child(t(label))))
                .children(rows),
        )
    }
}
