//! 整理完成后的移动动画与保留、取消

use super::*;
use crate::canvas::manage::frames::frame_of;
use std::time::Instant;

const MOVE: Duration = Duration::from_millis(520);
const WIDTH: f32 = 540.;
const HEIGHT: f32 = 56.;

type Boxes = HashMap<String, Rect>;

pub(in crate::canvas) struct Tidied {
    from: (Boxes, Boxes),
    to: (Boxes, Boxes),
    start: Instant,
    moving: bool,
    /// 整理前的撤销步数
    depth: usize,
    /// 保存成功后的撤销步数，之后有新的改动时收起提示
    saved: Option<usize>,
    /// 不显示保留与取消
    quiet: bool,
}

fn blend(boxes: &mut Boxes, from: &Boxes, to: &Boxes, progress: f32) {
    for (id, end) in to {
        if let (Some(start), Some(rect)) = (from.get(id), boxes.get_mut(id)) {
            rect.x = start.x + (end.x - start.x) * progress;
            rect.y = start.y + (end.y - start.y) * progress;
            rect.w = start.w + (end.w - start.w) * progress;
            rect.h = start.h + (end.h - start.h) * progress;
        }
    }
}

impl Canvas {
    pub(in crate::canvas) fn note_tidied(&mut self, from: (Boxes, Boxes)) {
        let to = (self.boxes.clone(), self.frame_boxes.clone());
        self.tidied = Some(Tidied { from, to, start: Instant::now(), moving: true, depth: self.undo.len(), saved: None, quiet: false });
    }

    /// 分镜组调整格数等操作只播放移动动画
    pub(in crate::canvas) fn tidied_quietly(&mut self) {
        if let Some(tidied) = &mut self.tidied {
            tidied.quiet = true;
        }
    }

    /// 画框折叠与展开：画框与其余节点滑到新位置，展开的成员从折叠的画框里散开
    pub(in crate::canvas) fn note_fold(&mut self, mut from: (Boxes, Boxes)) {
        for node in &self.nodes {
            let id = key(node);
            if let (false, Some(to), Some(frame)) = (from.0.contains_key(id), self.boxes.get(id), from.1.get(frame_of(node))) {
                from.0.insert(id.to_owned(), Rect { x: frame.x + 12., y: frame.y + 12., ..*to });
            }
        }
        self.note_tidied(from);
        self.tidied_quietly();
    }

    /// 推进移动动画，并核对整理是否仍是最近一次改动
    pub(in crate::canvas) fn glide_tidied(&mut self, window: &mut Window, cx: &App) {
        let idle = !self.busy && self.writes.is_empty();
        let depth = self.undo.len();
        let still = cx.reduce_motion() || self.drag.is_some();
        let Some(tidied) = &mut self.tidied else { return };
        let progress: f32 = tidied.start.elapsed().as_secs_f32() / MOVE.as_secs_f32();
        let mut landed = false;
        let moved = !tidied.moving;
        if tidied.moving && progress < 1. && !still {
            let progress = 1. - (1. - progress).powi(4);
            blend(&mut self.boxes, &tidied.from.0, &tidied.to.0, progress);
            blend(&mut self.frame_boxes, &tidied.from.1, &tidied.to.1, progress);
            window.request_animation_frame();
        } else {
            landed = std::mem::take(&mut tidied.moving);
        }
        let expired = if tidied.quiet { moved } else { idle }
            && match tidied.saved {
                _ if tidied.quiet => true,
                Some(saved) => saved != depth,
                None if depth > tidied.depth => {
                    tidied.saved = Some(depth);
                    false
                }
                None => true,
            };
        if landed {
            self.relayout();
        }
        if expired {
            if self.tidied.take().is_some_and(|tidied| tidied.moving) {
                self.relayout();
            }
        }
    }

    pub(in crate::canvas) fn tidied_bar(&self, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        self.tidied.as_ref().filter(|tidied| !tidied.quiet)?.saved?;
        if self.read_only || self.planning() || self.studio.active() {
            return None;
        }
        let width = WIDTH.min(self.visible_size().0 - 32.);
        let left = (self.visible_size().0 - width) / 2.;
        let bottom = self.dock_bottom() + frame::DOCK_HEIGHT + 16.;
        let choice = |id: &'static str, label: String| {
            div()
                .id(id)
                .w(px(76.))
                .h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .t_body()
                .cursor_pointer()
                .child(label)
        };
        let bar = div()
            .absolute()
            .left(px(left))
            .bottom(px(bottom))
            .w(px(width))
            .h(px(HEIGHT))
            .h_flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .child(div().size(px(32.)).flex_none().flex().items_center().justify_center().child(icon("tidy", 20, p.secondary)))
            .child(div().flex_1().min_w_0().truncate().t_body_strong().child(t("desktop.canvas.tidied.title")))
            .child(choice("tidied-undo", t("common.cancel")).bg(p.surface_hover).wash(p.surface_pressed).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tidied = None;
                    this.history(true, cx);
                    cx.notify();
                },
            )))
            .child(
                choice("tidied-keep", t("desktop.canvas.tidied.keep"))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(p.primary)
                    .text_color(p.inverse)
                    .hover(|d| d.opacity(0.88))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tidied = None;
                        cx.notify();
                    })),
            );
        Some(if cx.reduce_motion() {
            bar.into_any_element()
        } else {
            bar.with_animation("tidied-bar", Animation::new(Duration::from_millis(320)), move |bar, t| {
                let t = ui::motion::cubic_out(t);
                bar.opacity(t).bottom(px(bottom - 12. * (1. - t)))
            })
            .into_any_element()
        })
    }
}
