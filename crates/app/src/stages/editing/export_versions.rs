//! 成片版本下拉：第一项为剪辑方案的预览，其下为这套方案的成片版本（新的在前），选中即在预览区播放；
//! 点击版本名称就地改名，回车或失焦保存，Esc 取消；行尾的按钮下载这个版本的成片

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::Export;

use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;

pub struct VersionMenu {
    store: Entity<AppStore>,
    edit: String,
    episode: String,
    open: bool,
    rename: Option<(String, Entity<InputState>)>,
}

impl VersionMenu {
    pub fn new(store: Entity<AppStore>, edit: &str, episode: &str, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store, edit: edit.to_owned(), episode: episode.to_owned(), open: false, rename: None }
    }

    pub fn set_edit(&mut self, edit: &str, episode: &str, cx: &mut Context<Self>) {
        if self.edit != edit || self.episode != episode {
            self.edit = edit.to_owned();
            self.episode = episode.to_owned();
            cx.notify();
        }
    }

    /// 这套方案已经导出且文件可用的成片，新的在前；没有记下方案的旧成片按所在集归属
    pub fn versions(store: &AppStore, edit: &str, episode: &str) -> Vec<Export> {
        let Some(board) = store.board.as_ref() else { return Vec::new() };
        let mut list: Vec<Export> = board
            .exports
            .iter()
            .filter(|export| {
                export.status == "done"
                    && (export.edit.as_deref() == Some(edit) || (export.edit.is_none() && export.episode == episode))
                    && export.upload.as_deref().is_some_and(|upload| store.export_file(upload).is_some())
            })
            .cloned()
            .collect();

        list.sort_by_key(|export| std::cmp::Reverse(export.number));

        list
    }

    /// 正在改名的名称随菜单关闭或切换保存
    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        if let Some((key, state)) = self.rename.clone() {
            let value = state.read(cx).value();

            self.save_rename(&key, &value, cx);
        }
    }

    /// 选中成片版本（`None` 为剪辑方案的预览）：暂停后交给编辑状态，预览随之切换
    fn choose(&mut self, version: Option<Export>, cx: &mut Context<Self>) {
        self.commit_rename(cx);
        self.open = false;
        self.store.update(cx, |store, cx| {
            store.editing.playing = false;
            store.editing.version = version.map(|version| version.key);
            cx.notify();
        });
        cx.notify();
    }

    fn start_rename(&mut self, export: &Export, window: &mut Window, cx: &mut Context<Self>) {
        let name = export.name.clone();
        let state = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let key = export.key.clone();

        cx.subscribe_in(&state, window, {
            let key = key.clone();

            move |this, state, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.save_rename(&key, &state.read(cx).value(), cx),
                _ => {}
            }
        })
        .detach();

        state.update(cx, |state, cx| state.focus(window, cx));
        self.rename = Some((key, state));
        cx.notify();
    }

    fn save_rename(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        if self.rename.as_ref().is_none_or(|(current, _)| current != key) {
            return;
        }

        self.rename = None;
        self.store.update(cx, |store, cx| store.rename_export_version(key, value, cx));
        cx.notify();
    }
}

impl Render for VersionMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (versions, selected) = {
            let store = self.store.read(cx);

            (Self::versions(store, &self.edit, &self.episode), store.editing.version.clone())
        };
        let current = versions.iter().find(|version| Some(&version.key) == selected.as_ref()).cloned();
        let label = |version: &Export| {
            if versions.first().is_some_and(|first| first.key == version.key) {
                t_with("agent.editing.current", &[("version", version.number.to_string())])
            } else {
                t_with("agent.editing.version", &[("version", version.number.to_string())])
            }
        };
        let text = match &current {
            Some(version) => label(version),
            None if !versions.is_empty() => t("agent.editing.sequence"),
            None => t("agent.editing.noExport"),
        };

        let trigger = div()
            .id("version-trigger")
            .h(px(32.))
            .min_w_0()
            .max_w(px(256.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .rounded(px(10.))
            .t_body_strong()
            .bg(p.surface)
            .border_1()
            .border_color(if self.open { p.border } else { p.alpha2 })
            .hover(|style| style.border_color(p.border))
            .cursor_pointer()
            .child(div().min_w_0().truncate().child(text))
            .child(icon("chevron-down", 16, p.secondary))
            .on_click(cx.listener(|this, _, _, cx| {
                this.commit_rename(cx);
                this.open = !this.open;
                cx.notify();
            }));

        let row = |id: SharedString, selected: bool| {
            div()
                .id(id)
                .h(px(36.))
                .mt(px(1.))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .rounded(px(12.))
                .t_body()
                .cursor_pointer()
                .when(selected, |row| row.bg(p.surface_hover))
                .hover(|style| style.bg(p.surface_hover))
        };
        let check = |selected: bool| icon("check", 16, if selected { p.accent } else { gpui_kit::transparent_black().into() });

        let mut list = div()
            .id("version-list")
            .w(px(320.))
            .max_h(px(400.))
            .overflow_y_scroll()
            .p(px(8.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.rename.take().is_none() {
                        this.open = false;
                    }

                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row("version-sequence".into(), current.is_none())
                    .child(div().flex_1().min_w_0().truncate().px(px(4.)).child(t("agent.editing.sequence")))
                    .child(check(current.is_none()))
                    .on_click(cx.listener(|this, _, _, cx| this.choose(None, cx))),
            );

        if !versions.is_empty() {
            list = list.child(div().mx(px(8.)).my(px(8.)).h(px(1.)).bg(p.surface_hover));
        }

        for version in &versions {
            let selected = current.as_ref().is_some_and(|item| item.key == version.key);
            let editing = self.rename.as_ref().filter(|(key, _)| *key == version.key).map(|(_, state)| state.clone());
            let name: AnyElement = match editing {
                Some(state) => div().flex_1().min_w_0().child(Input::new(&state).appearance(false).bordered(false)).into_any_element(),
                None => {
                    let target = version.clone();

                    div()
                        .id(SharedString::from(format!("version-name-{}", version.key)))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .px(px(4.))
                        .rounded(px(8.))
                        .cursor_text()
                        .hover(|style| style.bg(p.surface_pressed))
                        .child(version.name.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_rename(&target, window, cx);
                        }))
                        .into_any_element()
                }
            };
            let key = version.key.clone();
            let chosen = version.clone();

            list = list.child(
                row(SharedString::from(format!("version-{}", version.key)), selected)
                    .child(div().w(px(96.)).flex_none().truncate().t_caption().text_color(p.tertiary).child(label(version)))
                    .child(name)
                    .child(
                        div()
                            .id(SharedString::from(format!("version-download-{}", version.key)))
                            .size(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|style| style.bg(p.surface_pressed))
                            .child(icon("download", 16, p.secondary))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.store.update(cx, |store, cx| store.download_export(&key, cx));
                            })),
                    )
                    .child(check(selected))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(Some(chosen.clone()), cx))),
            );
        }

        let popup = self.open.then(|| {
            let size = window.viewport_size();
            let entity = cx.entity();

            deferred(anchored().position(point(px(0.), px(0.))).snap_to_window().child(
                div().id("version-backdrop").w(size.width).h(size.height).on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.commit_rename(cx);
                        this.open = false;
                        cx.notify();
                    })
                }),
            ))
            .with_priority(15)
        });
        let popover = self.open.then(|| {
            deferred(anchored().anchor(Anchor::TopLeft).offset(point(px(0.), px(4.))).snap_to_window_with_margin(px(16.)).child(list))
                .with_priority(16)
        });

        div().relative().child(trigger).children(popup).children(popover)
    }
}
