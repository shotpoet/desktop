//! 项目的工作台：左侧为对话栏，右侧为画布（阶段页签与当前阶段的卡片）

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::chat::ChatPanel;
use crate::i18n::t;
use crate::stages::{Stage, assets::AssetsStage, editing::EditingStage, script::ScriptStage, storyboard::StoryboardStage};
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;

pub struct WorkspaceView {
    chat: Entity<ChatPanel>,
    script: Entity<ScriptStage>,
    assets: Entity<AssetsStage>,
    storyboard: Entity<StoryboardStage>,
    editing: Entity<EditingStage>,
    stage: Stage,
}

impl WorkspaceView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            chat: cx.new(|cx| ChatPanel::new(store.clone(), window, cx)),
            script: cx.new(|cx| ScriptStage::new(store.clone(), window, cx)),
            assets: cx.new(|cx| AssetsStage::new(store.clone(), cx)),
            storyboard: cx.new(|cx| StoryboardStage::new(store.clone(), cx)),
            editing: cx.new(|cx| EditingStage::new(store, cx)),
            stage: Stage::Script,
        }
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();

        let tabs = div().h_flex().gap_1().children(Stage::ALL.into_iter().map(|stage| {
            let active = self.stage == stage;

            div()
                .id(SharedString::from(format!("stage-{}", stage.label_key())))
                .h_flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(4.))
                .rounded_full()
                .t_body()
                .cursor_pointer()
                .text_color(if active { p.primary } else { p.secondary })
                .when(active, |tab| tab.bg(p.surface).shadow(p.popover()))
                .child(icon(stage.icon(), 20, if active { p.primary } else { p.secondary }))
                .child(t(stage.label_key()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stage = stage;
                    cx.notify();
                }))
        }));

        let card = match self.stage {
            Stage::Script => self.script.clone().into_any_element(),
            Stage::Assets => self.assets.clone().into_any_element(),
            Stage::Storyboard => self.storyboard.clone().into_any_element(),
            Stage::Editing => self.editing.clone().into_any_element(),
        };

        div().h_flex().size_full().bg(p.surface).child(self.chat.clone()).child(
            div()
                .v_flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .bg(p.background)
                .child(div().h_flex().justify_center().py_3().child(div().p(px(4.)).rounded_full().bg(p.surface_hover).child(tabs)))
                .child(div().flex_1().min_h_0().flex().justify_center().px_6().pb_6().child(card)),
        )
    }
}
