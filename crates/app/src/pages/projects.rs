//! 项目类型、创建入口与当前工作区的项目顺序

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::{agent::Project, api::canvas_projects::CanvasProject};

use super::nav;
use crate::i18n::t;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Canvas,
    Agent,
}

impl Kind {
    pub fn label(self) -> String {
        t(match self {
            Self::Canvas => "nav.canvas",
            Self::Agent => "nav.agent",
        })
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Canvas => "nav-canvas",
            Self::Agent => "nav-agent",
        }
    }

    pub fn badge(self, p: Palette) -> Div {
        let color = if self == Self::Canvas { p.accent } else { p.secondary };
        div()
            .h_flex()
            .items_center()
            .flex_none()
            .rounded(px(5.))
            .h(px(18.))
            .px(px(5.))
            .bg(color.opacity(0.1))
            .text_color(color)
            .t_label()
            .whitespace_nowrap()
            .child(self.label())
    }
}

/// 同名项目与已关联的两个项目均按各自的类型和标识打开
pub fn recent(agents: &[Project], canvases: &[CanvasProject]) -> Vec<(Kind, usize)> {
    let agents = agents.iter().enumerate().map(|(i, project)| {
        let at = chrono::DateTime::parse_from_rfc3339(&project.updated_at).map_or(0, |date| date.timestamp_millis());
        (at, Kind::Agent, i)
    });
    let canvases = canvases.iter().enumerate().map(|(i, project)| (project.updated_at, Kind::Canvas, i));
    let mut entries = agents.chain(canvases).collect::<Vec<_>>();
    entries.sort_by_key(|&(at, _, _)| std::cmp::Reverse(at));
    entries.into_iter().map(|(_, kind, i)| (kind, i)).collect()
}

pub fn choices(p: Palette, selected: Option<Kind>, busy: bool, agent: Option<bool>) -> Div {
    div().h_flex().size_full().gap(px(8.)).children([Kind::Canvas, Kind::Agent].into_iter().map(|kind| {
        let denied = kind == Kind::Agent && agent != Some(true);
        let current = selected == Some(kind);
        let color = if kind == Kind::Canvas { p.accent } else { p.primary };
        div()
            .id(if kind == Kind::Canvas { "create-canvas" } else { "create-agent" })
            .flex_1()
            .h_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .rounded(px(12.))
            .bg(if current { p.well().blend(p.accent.opacity(0.07)) } else { p.well() })
            .text_color(p.primary)
            .border_1()
            .border_color(if current { p.accent } else { p.panel_border() })
            .t_body_strong()
            .child(div().size(px(44.)).flex().items_center().justify_center().rounded(px(12.)).bg(color.opacity(0.1)).child(icon(
                kind.glyph(),
                24,
                color,
            )))
            .child(kind.label())
            .when(denied, |el| {
                el.child(div().t_caption().child(t(if agent.is_none() { "common.loading" } else { "canvasAgent.unavailable" })))
            })
            .when(busy || denied, |el| el.opacity(0.55))
            .when(!busy && !denied, |el| {
                el.cursor_pointer()
                    .hover(move |el| if current { el } else { el.border_color(p.border_strong) })
                    .active(move |el| el.bg(p.surface_hover))
                    .on_click(move |_, _, cx| nav::new_project(Some(kind), cx))
            })
    }))
}
