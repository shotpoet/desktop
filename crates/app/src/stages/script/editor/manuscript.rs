//! 画布文本的排版：标题、场次、引用与正文，一行对应一个块

use super::*;

/// 文档的来源与排版：剧本页按 Markdown 解析，画布文本按行对应
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Page,
    /// 画布上的文本卡片
    Card,
    /// 展开后的文稿
    Sheet,
}

/// 占位文字与光标的间距
pub(super) const LEAD: f32 = 7.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Title,
    Scene,
    Rule,
    Speaker,
    Speech,
    Body,
}

/// 整行都在引号里的对白按引用显示
pub(crate) fn spoken(line: &str) -> bool {
    line.chars().count() <= 60 && matches!((line.chars().next(), line.chars().last()), (Some('“'), Some('”')) | (Some('「'), Some('」')))
}

impl Look {
    /// 块与上一块的间距
    fn gap(self, before: Option<Face>, face: Face) -> f32 {
        let sheet = self == Look::Sheet;
        let Some(before) = before else { return 0. };
        let quoted = |face: Face| matches!(face, Face::Speaker | Face::Speech);
        let below: f32 = match before {
            Face::Title => {
                if sheet {
                    25.
                } else {
                    6.
                }
            }
            Face::Scene => {
                if sheet {
                    32.
                } else {
                    6.
                }
            }
            Face::Rule => {
                if sheet {
                    16.
                } else {
                    7.
                }
            }
            _ if quoted(before) && !quoted(face) => {
                if sheet {
                    36.
                } else {
                    4.
                }
            }
            _ => 0.,
        };
        let above: f32 = match face {
            Face::Rule => {
                if sheet {
                    16.
                } else {
                    7.
                }
            }
            _ if quoted(face) && !quoted(before) => {
                if sheet {
                    20.
                } else {
                    4.
                }
            }
            _ => 0.,
        };
        if sheet { below.max(above) } else { below + above }
    }

    fn style(self, face: Face, p: &Palette) -> TextStyleBase {
        let sheet = self == Look::Sheet;
        let (size, line, weight, color, serif) = match face {
            Face::Title if sheet => (24., 34., FontWeight::BOLD, p.primary, true),
            Face::Title => (20., 28., FontWeight::BOLD, p.primary, true),
            Face::Scene if sheet => (14., 20., FontWeight::NORMAL, p.accent, false),
            Face::Scene => (12., 16., FontWeight::NORMAL, p.accent, false),
            Face::Speaker if sheet => (14., 20., FontWeight::MEDIUM, p.secondary, false),
            Face::Speaker => (12., 18., FontWeight::NORMAL, p.secondary, false),
            Face::Speech if sheet => (18., 28., FontWeight::BOLD, p.primary, true),
            Face::Speech => (14., 20., FontWeight::BOLD, p.primary, true),
            _ if sheet => (16., 32., FontWeight::NORMAL, p.primary, false),
            _ => (14., 20., FontWeight::NORMAL, p.primary, false),
        };
        TextStyleBase { size, line, weight, color, mono: false, serif }
    }
}

impl Editor {
    fn quoted(&self, index: usize) -> bool {
        let block = &self.model.doc.blocks[index];
        matches!(block.kind, Kind::Paragraph) && (block.quote || spoken(block.string().trim()))
    }

    fn face(&self, index: usize) -> Face {
        match self.model.doc.blocks[index].kind {
            Kind::Heading(1) => Face::Title,
            Kind::Heading(_) => Face::Scene,
            Kind::Rule => Face::Rule,
            _ if !self.quoted(index) => Face::Body,
            _ => {
                let first = index == 0 || !self.quoted(index - 1);
                let more = index + 1 < self.model.doc.blocks.len() && self.quoted(index + 1);
                if first && more { Face::Speaker } else { Face::Speech }
            }
        }
    }

    pub(super) fn line_view(&self, index: usize, window: &Window, p: &Palette) -> AnyElement {
        let scale = self.scale;
        let face = self.face(index);
        let gap = self.look.gap(index.checked_sub(1).map(|before| self.face(before)), face);
        if face == Face::Rule {
            self.layouts.borrow_mut()[index] = None;
            let current = self.model.head.block == index;
            return div()
                .mt(scale.px(gap))
                .w_full()
                .h(scale.px(1.).max(px(1.)))
                .bg(if current { p.accent } else { p.border })
                .into_any_element();
        }
        let base = self.look.style(face, p);
        let text = self.text_element(index, &self.model.doc.blocks[index], &base, window, p);
        let row = div().w_full().text_size(scale.px(base.size)).line_height(scale.px(base.line)).child(text);
        let sheet = self.look == Look::Sheet;
        match face {
            // 说话人与对白之间的留白在竖线之内，竖线保持连续
            Face::Speaker | Face::Speech => div()
                .mt(scale.px(gap))
                .w_full()
                .when(sheet, |d| d.pl(scale.px(18.)).ml(scale.px(2.)).border_l(scale.px(3.)))
                .when(!sheet, |d| d.pl(scale.px(10.)).border_l(scale.px(2.).max(px(1.))))
                .when(sheet && face == Face::Speaker, |d| d.pb(scale.px(8.)))
                .border_color(p.accent)
                .child(row)
                .into_any_element(),
            _ => row.mt(scale.px(gap)).into_any_element(),
        }
    }
}

impl Editor {
    /// 载入画布文本
    pub fn load_lines(&mut self, text: &str, cx: &mut Context<Self>) {
        let (anchor, head) = (self.model.anchor, self.model.head);
        self.load("", cx);
        self.model.doc = super::super::doc::Doc::from_lines(text);
        self.model.lined = true;
        let (anchor, head) = (self.model.clamp(anchor), self.model.clamp(head));
        self.model.set_selection(anchor, head);
    }

    pub fn lines(&self) -> String {
        self.model.doc.to_lines()
    }

    pub fn composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn arrange(&mut self, look: Look, factor: f32, cx: &mut Context<Self>) {
        let scale = PageScale::of(factor);
        if self.look != look || self.scale != scale {
            self.look = look;
            self.scale = scale;
            cx.notify();
        }
    }

    /// 点在文字以外的留白时，光标落到最近的位置
    pub fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.bounds.get().contains(&event.position) {
            self.mouse_down(event, window, cx);
        }
    }
}
