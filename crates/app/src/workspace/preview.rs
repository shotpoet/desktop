//! 缩小到放不下操作区时，使用当前文档与已加载的素材显示卡片预览

use super::*;
use crate::images::Thumb;
use crate::stages::storyboard::logic::media_view;
use crate::store::assets::current_version;

impl WorkspaceView {
    pub(super) fn preview(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let scale = self.viewport.scale;
        let unit = |n: f32| px(n * scale);
        let mut page = div()
            .v_flex()
            .size_full()
            .rounded(unit(20.))
            .overflow_hidden()
            .shadow(ring(p))
            .bg(p.surface)
            .text_size(unit(14.))
            .line_height(unit(21.))
            .text_color(p.primary);
        let active = store.board.as_ref().filter(|board| Some(&board.project.key) == store.project.as_ref());
        let header = div()
            .h_flex()
            .items_center()
            .flex_none()
            .h(unit(48.))
            .px(unit(16.))
            .gap(unit(8.))
            .bg(p.background)
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(self.stage.icon(), (20. * scale).round() as u32, p.primary))
            .child(t(self.stage.label_key()));
        page = page.child(header);
        if let Some(board) = active {
            let mut body = div().v_flex().p(unit(24.)).gap(unit(12.)).overflow_hidden();
            let mut rows = vec![];
            match self.stage {
                Stage::Script => {
                    let content = self.script.read(cx).preview_text(cx);
                    body = body.child(if content.is_empty() { board.project.name.clone() } else { content });
                }
                Stage::Assets => {
                    for asset in board.assets.iter().take(10) {
                        let media = current_version(asset).map(|v| store.media(v));
                        let image = media.filter(|m| !m.missing).and_then(|m| m.image_key(640));
                        rows.push((asset.name.as_str(), image));
                    }
                }
                Stage::Storyboard => {
                    for shot in board.shots.iter().filter(|s| s.status != "skipped").take(10) {
                        let image = shot.media.iter().filter(|m| m.adopted).find_map(|m| {
                            let view = media_view(board, m, &store.assets.paths)?;
                            if view.video { view.poster } else { Some(view.src) }
                        });
                        rows.push((shot.name.as_str(), image));
                    }
                }
                Stage::Editing => {
                    for edit in board.edits.iter().take(10) {
                        rows.push((edit.name.as_str(), None));
                    }
                }
            }
            if self.stage != Stage::Script && rows.is_empty() {
                body = body.child(board.project.name.clone());
            }
            for (i, (name, key)) in rows.into_iter().enumerate() {
                let row = div().h_flex().items_center().gap(unit(12.)).flex_none().h(unit(48.));
                let image = key.as_deref().and_then(|key| store.images.get(key));
                let lead = match image {
                    Some(Thumb::Ready(image)) => div()
                        .size(unit(48.))
                        .rounded(unit(6.))
                        .overflow_hidden()
                        .child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover)),
                    _ => div().w(unit(48.)).text_center().text_color(p.tertiary).child(format!("{:02}", i + 1)),
                };
                body = body.child(row.child(lead.flex_none()).child(div().min_w_0().truncate().child(name.to_owned())));
            }
            page = page.child(body);
        }
        page.id("stage-preview")
            .cursor_pointer()
            .tooltip(crate::ui::tooltip::text(t("agent.workspace.actualSize")))
            .on_click(cx.listener(|this, _, _, cx| this.recenter(cx)))
            .into_any_element()
    }
}
