//! 剧本阶段

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Episode, Workspace};

use crate::images::Images;
use crate::stages::{Stage, card, empty, thumb};
use crate::store::AppStore;

fn body(workspace: &Workspace) -> AnyElement {
    let body = workspace.script.as_ref().map(|script| script.body.trim().to_owned()).unwrap_or_default();
    let worldview = workspace.script.as_ref().map(|script| script.worldview.trim().to_owned()).unwrap_or_default();

    if body.is_empty() && worldview.is_empty() && workspace.episodes.is_empty() {
        return empty("还没有剧本");
    }

    let episodes = workspace.episodes.iter().map(|episode: &Episode| {
        div()
            .v_flex()
            .gap_1()
            .child(div().child(format!("第 {} 集 {}", episode.number, episode.title)))
            .child(div().text_sm().opacity(0.7).child(episode.synopsis.clone()))
    });

    div()
        .v_flex()
        .gap_4()
        .when(!body.is_empty(), |column| column.child(TextView::markdown("script-body", body.clone())))
        .when(!workspace.episodes.is_empty(), |column| column.child(div().v_flex().gap_3().child(div().opacity(0.6).text_sm().child("分集")).children(episodes)))
        .when(!worldview.is_empty(), |column| column.child(div().v_flex().gap_2().child(div().opacity(0.6).text_sm().child("世界观")).child(TextView::markdown("script-worldview", worldview.clone()))))
        .into_any_element()
}


pub struct ScriptStage {
    store: Entity<AppStore>,
}

impl ScriptStage {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store }
    }
}

impl Render for ScriptStage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let body = match store.board.as_ref() {
            Some(board) => body(board),
            None => empty(&crate::i18n::t("common.loading")),
        };

        card(Stage::Script, crate::i18n::t(Stage::Script.label_key()), body)
    }
}
