//! ShotPoet 的窗口操作、色板和发布状态

use super::*;
use crate::{
    stages::editing::{effects::slug, timeline::Tint},
    store::ExportPhase,
    theme::Palette,
};
use studio::{Action, Color, HostBar, HostColors, WindowButtons, Words};

pub(super) fn window_buttons(window: &Window) -> Option<WindowButtons> {
    let client = cfg!(windows) || (cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Client { .. }));
    if !client || window.is_fullscreen() {
        return None;
    }
    let controls = window.window_controls();
    Some(WindowButtons {
        minimize: window.is_minimizable() && controls.minimize,
        maximize: window.is_resizable() && controls.maximize,
        maximized: window.is_maximized(),
    })
}

/// 编辑器里效果、参数与文字样式的译名，取语言包的 `effects` 分区
pub(super) fn word(kind: Words, key: &str) -> Option<String> {
    let key = match kind {
        Words::Pack => format!("effects.names.{}", key.trim_start_matches("concat.").replace('.', "-")),
        Words::Shelf => format!("effects.categories.{}", slug(key)),
        Words::Knob => format!("effects.params.{}", slug(key)),
        Words::Choice => format!("effects.options.{}", slug(key)),
        Words::Section => format!("effects.sections.{}", slug(key)),
        Words::Look => format!("effects.looks.{}", slug(key)),
    };
    let text = t(&key);

    (text != key).then_some(text)
}

fn color(value: Rgba) -> Color {
    let byte = |c: f32| (c * 255.).round() as u8;
    Color::from_rgb_u8(byte(value.r), byte(value.g), byte(value.b))
}

fn palette(p: Palette) -> HostColors {
    HostColors {
        active: true,
        page: color(p.background),
        panel: color(p.surface),
        well: color(p.surface_hover),
        field: color(p.surface_hover),
        field_hover: color(p.surface_pressed),
        field_active: color(p.border),
        line: color(p.border),
        line_strong: color(p.border_strong),
        fg: color(p.primary),
        fg_muted: color(p.secondary),
        fg_dim: color(p.secondary.blend(p.tertiary.opacity(0.2))),
        accent: color(p.accent),
        inverse: color(p.inverse),
        picture: color(Tint::Video.tone(p).back),
        picture_ink: color(Tint::Video.tone(p).text),
        sound: color(Tint::Speech.tone(p).back),
        sound_ink: color(Tint::Speech.tone(p).text),
        words: color(Tint::Subtitle.tone(p).back),
        words_ink: color(Tint::Subtitle.tone(p).text),
    }
}

impl Studio {
    pub(super) fn sync_bar(&self, cx: &App) {
        let Some(editor) = &self.editor else { return };
        let p = cx.theme().desk();
        editor.set_colors(p.dark, palette(p));
        let store = self.store.read(cx);
        let progress = match self.cut.as_ref().and(store.export.job.as_ref()).map(|job| &job.phase) {
            Some(ExportPhase::Rendering(share)) => format!("{:.0}% · {}", share * 100., t("common.cancel")),
            Some(ExportPhase::Uploading | ExportPhase::Saving | ExportPhase::Preparing { .. }) => t("common.cancel"),
            _ => String::new(),
        };
        editor.set_bar(HostBar {
            standalone: self.cut.is_none(),
            import_hint: t("studio.importHint").into(),
            timeline_hint: t("studio.timelineHint").into(),
            back: t("studio.back").into(),
            saving: t("studio.saving").into(),
            media: t(if self.cut.is_none() { "studio.importFiles" } else { "studio.media" }).into(),
            publish: t(if self.cut.is_none() { "studio.newProject" } else { "studio.publish" }).into(),
            progress: progress.into(),
        });
    }

    pub(super) fn action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Back => cx.defer(|cx| {
                leave(cx);
            }),
            Action::MoveWindow => window.start_window_move(),
            Action::ZoomWindow => window.zoom_window(),
            Action::MinimizeWindow => window.minimize_window(),
            Action::CloseWindow => window.defer(cx, crate::root::Root::close_window),
            Action::Projects => self.open_projects(window, cx),
            Action::OpenProject(path) => self.switch_project(Some(path), window, cx),
            Action::Media if self.cut.is_none() => self.import_files(cx),
            Action::Media => self.open_library(cx),
            Action::Publish if self.cut.is_none() => self.switch_project(None, window, cx),
            Action::Publish if self.store.read(cx).export.job.as_ref().is_some_and(|j| j.busy()) => {
                self.store.update(cx, AppStore::cancel_export)
            }
            Action::Publish => self.publish(cx),
        }
    }
}
