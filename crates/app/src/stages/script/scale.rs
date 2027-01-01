//! 工作台的缩放只作用于文档内容，工具栏与浮层按窗口尺寸布局

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PageScale(f32);

impl PageScale {
    pub(super) const NORMAL: Self = Self(1.);

    pub(super) fn of(factor: f32) -> Self {
        Self(factor)
    }

    pub(super) fn px(self, value: f32) -> Pixels {
        px(value * self.0)
    }

    pub(super) fn page(self) -> Div {
        div().pt(rems(2. * self.0)).pb(rems(2.5 * self.0))
    }

    pub(super) fn body(self) -> Div {
        div().text_size(self.px(14.)).line_height(self.px(20.)).font_weight(FontWeight::NORMAL)
    }

    pub(super) fn caption(self) -> Div {
        div().text_size(self.px(12.)).line_height(self.px(16.)).font_weight(FontWeight::NORMAL)
    }
}

const PREVIEW_CHARS: usize = 600;

/// 台词本和故事板在排版时收集开头的文字
#[derive(Default)]
pub(super) struct Excerpt {
    text: String,
    len: usize,
}

impl Excerpt {
    pub(super) fn push(&mut self, line: &str) {
        if self.len >= PREVIEW_CHARS || line.is_empty() {
            return;
        }
        if self.len > 0 {
            self.text.push('\n');
            self.len += 1;
        }
        for ch in line.chars().take(PREVIEW_CHARS - self.len) {
            self.text.push(ch);
            self.len += 1;
        }
    }
}

impl ScriptStage {
    pub(crate) fn set_view_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        let scale = PageScale(scale.clamp(0.15, 3.));
        if scale == self.scale {
            return;
        }
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(offset.x, offset.y * (scale.0 / self.scale.0)));
        self.scale = scale;
        for editor in [&self.story, &self.worldview, &self.screenplay] {
            editor.update(cx, |editor, cx| {
                editor.scale = scale;
                editor.selection_rect.set(None);
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(crate) fn preview_text(&self, cx: &App) -> String {
        if self.project.is_none() || self.store.read(cx).project != self.project {
            return String::new();
        }
        let Some(editor) = self.editor(self.tab) else {
            return self.excerpt.text.clone();
        };
        let blocks = &editor.read(cx).model.doc.blocks;
        blocks
            .iter()
            .filter(|block| !block.is_empty())
            .enumerate()
            .flat_map(|(index, block)| (index != 0).then_some('\n').into_iter().chain(block.text.iter().map(|ch| ch.c)))
            .take(PREVIEW_CHARS)
            .collect()
    }
}
