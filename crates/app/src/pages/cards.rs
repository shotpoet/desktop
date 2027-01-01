//! 项目卡：首页、我的项目与回收站共用，包含 Agent 项目的改名、选项菜单与删除；画布项目的卡由 `CanvasProjects` 绘制

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState, SelectAll};
use gpui_kit::*;
use shotpoet_core::agent::Project;

use super::canvas_projects::CanvasProjects;
use super::nav;
use super::projects::Kind;
use super::widgets::{date_folder, date_stamp, first_cover, rename_field, when};
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::store::shelf::{Folder, Space, item_id};
use crate::theme::ThemeExt;
use crate::ui::dialog::{Confirm, confirm};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView, show};
use crate::ui::paper::{self, Look, Paper};
use crate::ui::popup::{Align, CellMap, Place, Side};
use crate::ui::{WindowCallback, icon, toast};

/// 卡片所在的页面决定的样式与操作
#[derive(Clone, Default)]
pub struct Setting {
    pub look: Look,
    /// 在回收站里：菜单为恢复与彻底删除，点击卡片不打开项目
    pub recycled: bool,
    /// 批量选择时是否选中与点击后的操作
    pub picked: Option<bool>,
    pub on_pick: Option<WindowCallback>,
}

/// 文件夹在改名与菜单状态里的标识
fn folder_key(id: &str) -> String {
    format!("folder:{id}")
}

pub struct ProjectCards {
    store: Entity<AppStore>,
    canvases: Entity<CanvasProjects>,
    /// 正在改名的项目与它的输入框
    editing: Option<(String, Entity<InputState>)>,
    menu: Option<(String, Entity<MenuView>)>,
    cells: CellMap,
    removing: Vec<String>,
    saving: bool,
}

/// 菜单项「移到文件夹」，`space` 为所在的页面
pub fn folder_entry(store: &Entity<AppStore>, space: Space, item: &str, cx: &App) -> Entry {
    let folders = store.read(cx).shelf.folders_in(space).cloned().collect::<Vec<Folder>>();
    let current = store.read(cx).shelf.folder_of(space, item).map(|folder| folder.id.clone());
    let mut entries = folders
        .into_iter()
        .map(|folder| {
            let (store, item, id) = (store.clone(), item.to_owned(), folder.id.clone());
            let checked = current.as_deref() == Some(folder.id.as_str());

            Entry::Item(
                Item::new(folder.name, move |_, cx| {
                    store.update(cx, |store, cx| store.file_items(space, std::slice::from_ref(&item), Some(&id), cx));
                })
                .icon("nav-projects")
                .checked(checked),
            )
        })
        .collect::<Vec<_>>();
    if !entries.is_empty() {
        entries.push(Entry::Separator);
    }
    if current.is_some() {
        let (store, item) = (store.clone(), item.to_owned());
        entries.push(Entry::Item(
            Item::new(t("desktop.folder.takeOut"), move |_, cx| {
                store.update(cx, |store, cx| store.file_items(space, std::slice::from_ref(&item), None, cx));
            })
            .icon("undo"),
        ));
    }
    let (store, item) = (store.clone(), item.to_owned());
    entries.push(Entry::Item(
        Item::new(t("desktop.folder.new"), move |_, cx| {
            store.update(cx, |store, cx| {
                let id = store.create_folder(space, t("desktop.folder.untitled"), cx);
                store.file_items(space, std::slice::from_ref(&item), Some(&id), cx);
            });
        })
        .icon("plus"),
    ));

    Entry::Submenu { icon: Some("nav-projects"), label: t("desktop.folder.move").into(), trail: None, width: 220., entries }
}

/// 菜单项「移到回收站」
pub fn recycle_entry(store: &Entity<AppStore>, item: String) -> Entry {
    let store = store.clone();

    Entry::Item(
        Item::new(t("desktop.recycle.move"), move |_, cx| {
            store.update(cx, |store, cx| store.recycle(std::slice::from_ref(&item), cx));
            toast::show(cx, t("desktop.recycle.moved"), true);
        })
        .icon("nav-recycle"),
    )
}

pub fn restore_entry(store: &Entity<AppStore>, item: String) -> Entry {
    let store = store.clone();

    Entry::Item(
        Item::new(t("desktop.recycle.restore"), move |_, cx| {
            store.update(cx, |store, cx| store.restore_items(std::slice::from_ref(&item), cx))
        })
        .icon("undo"),
    )
}

impl ProjectCards {
    pub fn new(store: Entity<AppStore>, canvases: Entity<CanvasProjects>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe(&canvases, |_, _, cx| cx.notify()).detach();

        Self { store, canvases, editing: None, menu: None, cells: CellMap::default(), removing: Vec::new(), saving: false }
    }

    pub fn canvases(&self) -> &Entity<CanvasProjects> {
        &self.canvases
    }

    /// 新建文件夹并进入改名
    pub fn add_folder(&mut self, space: Space, window: &mut Window, cx: &mut Context<Self>) {
        let name = t("desktop.folder.untitled");
        let id = self.store.update(cx, |store, cx| store.create_folder(space, name.clone(), cx));
        self.start_rename(&folder_key(&id), &name, window, cx);
    }

    /// 移出回收站里的多项，并从云端删除其中的项目
    pub fn purge(&mut self, items: &[String], cx: &mut Context<Self>) {
        let keys = |prefix: &str| items.iter().filter_map(|item| item.strip_prefix(prefix).map(str::to_owned)).collect::<Vec<_>>();
        for id in keys("folder:") {
            self.store.update(cx, |store, cx| store.remove_folder(&id, cx));
        }
        for key in keys("agent:") {
            self.remove(&key, cx);
        }
        self.canvases.update(cx, |page, cx| page.purge(&keys("canvas:"), cx));
    }

    fn start_rename(&mut self, key: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let value = name.to_owned();
        let state = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let owner = key.to_owned();

        cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.save_name(&owner, true, cx),
            InputEvent::Blur => this.save_name(&owner, false, cx),
            _ => {}
        })
        .detach();
        state.update(cx, |state, cx| state.focus(window, cx));
        window.dispatch_action(SelectAll.boxed_clone(), cx);
        self.editing = Some((key.to_owned(), state));
        self.menu = None;
        cx.notify();
    }

    /// 回车或失焦保存：名称为空或没有变化时直接收起；回车保存失败时留在输入框
    fn save_name(&mut self, key: &str, keep: bool, cx: &mut Context<Self>) {
        let Some((editing, state)) = self.editing.clone() else { return };
        if editing != key || self.saving {
            return;
        }

        let name = state.read(cx).value().trim().to_owned();
        if let Some(id) = key.strip_prefix("folder:") {
            self.editing = None;
            if !name.is_empty() {
                self.store.update(cx, |store, cx| store.rename_folder(id, name, cx));
            }
            return cx.notify();
        }
        let current =
            self.store.read(cx).projects.iter().find(|project| project.key == key).map(|project| project.name.clone()).unwrap_or_default();
        if name.is_empty() || name == current {
            self.editing = None;
            cx.notify();
            return;
        }

        self.saving = true;
        let entity = cx.entity();
        self.store.update(cx, |store, cx| {
            store.rename_project(
                key,
                name,
                move |ok, cx| {
                    entity.update(cx, |this, cx| {
                        this.saving = false;
                        if ok || !keep {
                            this.editing = None;
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn ask_delete(&mut self, project: &Project, cx: &mut Context<Self>) {
        let key = project.key.clone();
        let entity = cx.entity();

        self.menu = None;
        confirm(
            cx,
            Confirm {
                title: t("agent.projects.delete").into(),
                text: t_with("agent.projects.deleteText", &[("name", project.name.clone())]).into(),
                ok: t("common.delete").into(),
                danger: true,
                on_ok: Rc::new(move |_, cx| {
                    let key = key.clone();
                    entity.update(cx, |this, cx| this.remove(&key, cx));
                }),
            },
        );
        cx.notify();
    }

    /// 从云端删除项目
    pub fn remove(&mut self, key: &str, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let target = key.to_owned();

        self.removing.push(key.to_owned());
        self.store.update(cx, |store, cx| {
            store.delete_project(
                key,
                move |ok, cx| {
                    entity.update(cx, |this, cx| {
                        this.removing.retain(|key| *key != target);
                        if ok {
                            this.store.update(cx, |store, cx| store.forget_item(&item_id(Kind::Agent, &target), cx));
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }

    fn open_menu(&mut self, project: &Project, recycled: bool, cx: &mut Context<Self>) {
        if self.menu.take().is_some_and(|(key, _)| key == project.key) {
            return cx.notify();
        }
        let page = cx.entity().downgrade();
        let item = item_id(Kind::Agent, &project.key);
        let entries = if recycled {
            let owned = project.clone();
            let delete = Item::new(t("desktop.recycle.purge"), move |_, cx| {
                let owned = owned.clone();
                let _ = page.update(cx, |this, cx| this.ask_delete(&owned, cx));
            })
            .icon("delete");

            vec![restore_entry(&self.store, item), Entry::Separator, Entry::Item(delete)]
        } else {
            let (key, name) = (project.key.clone(), project.name.clone());
            let rename = Item::new(t("agent.projects.rename"), move |window, cx| {
                let (key, name) = (key.clone(), name.clone());
                let _ = page.update(cx, |this, cx| this.start_rename(&key, &name, window, cx));
            })
            .icon("edit");

            vec![
                Entry::Item(rename),
                folder_entry(&self.store, Space::Projects, &item, cx),
                Entry::Separator,
                recycle_entry(&self.store, item),
            ]
        };
        let view = cx.new(|_| MenuView::new(entries, 220.));

        cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((project.key.clone(), view));
        cx.notify();
    }

    fn open_folder_menu(&mut self, folder: &Folder, recycled: bool, cx: &mut Context<Self>) {
        let key = folder_key(&folder.id);
        if self.menu.take().is_some_and(|(open, _)| open == key) {
            return cx.notify();
        }
        let page = cx.entity().downgrade();
        let entries = if recycled {
            let id = folder.id.clone();
            let store = self.store.clone();
            let delete = Item::new(t("desktop.recycle.purge"), move |_, cx| store.update(cx, |store, cx| store.remove_folder(&id, cx)))
                .icon("delete");

            vec![restore_entry(&self.store, folder.item()), Entry::Separator, Entry::Item(delete)]
        } else {
            let (key, name) = (key.clone(), folder.name.clone());
            let rename = Item::new(t("desktop.folder.rename"), move |window, cx| {
                let (key, name) = (key.clone(), name.clone());
                let _ = page.update(cx, |this, cx| this.start_rename(&key, &name, window, cx));
            })
            .icon("edit");

            vec![Entry::Item(rename), Entry::Separator, recycle_entry(&self.store, folder.item())]
        };
        let view = cx.new(|_| MenuView::new(entries, 220.));
        cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((key, view));
        cx.notify();
    }

    /// 改名输入框或名称
    fn title(&self, key: &str, name: &str, label: String, cx: &mut Context<Self>) -> AnyElement {
        match self.editing.as_ref().filter(|(editing, _)| editing == key) {
            Some((_, state)) => rename_field(
                state,
                label,
                cx.theme(),
                cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.editing = None;
                        cx.notify();
                    }
                }),
            ),
            None => paper::title(name.to_owned()),
        }
    }

    fn overlay(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, view) = self.menu.as_ref().filter(|(open, _)| open == key)?;
        let page = cx.entity().downgrade();

        Some(show(window, cx, view, self.cells.get(key).get(), Place::new(Side::Below, Align::End, 4.), move |_, cx| {
            let _ = page.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        }))
    }

    /// 文件夹卡：`size` 为宽高，资产库的时间用等宽字体
    pub fn folder(
        &self,
        folder: &Folder,
        size: (f32, f32),
        setting: Setting,
        on_open: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = folder_key(&folder.id);
        let title = self.title(&key, &folder.name, t("desktop.folder.name"), cx);
        let stamped = folder.space != Space::Projects;
        let time = if stamped { date_stamp(folder.created_at) } else { date_folder(folder.created_at) };
        let card = paper::Folder::new(format!("folder-{}", folder.id), size.0, size.1, title, time).picked(setting.picked);
        let card = if stamped { card.mono() } else { card };

        match setting.on_pick {
            Some(pick) => card.on_open(move |window, cx| pick(window, cx)).into_any_element(),
            None => {
                let (page, owned, recycled) = (cx.weak_entity(), folder.clone(), setting.recycled);
                let overlay = self.overlay(&key, window, cx);
                let card = card.menu(self.cells.get(&key), t("desktop.folder.options"), overlay, move |_, cx| {
                    let _ = page.update(cx, |this, cx| this.open_folder_menu(&owned, recycled, cx));
                });
                if recycled { card.into_any_element() } else { card.on_open(on_open).into_any_element() }
            }
        }
    }

    /// 第 `index` 个 Agent 或画布项目的卡片
    pub fn card(&self, kind: Kind, index: usize, width: f32, setting: Setting, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match kind {
            Kind::Canvas => self.canvases.update(cx, |page, cx| page.project_card(index, width, setting, window, cx)),
            Kind::Agent => self.agent_card(index, width, setting, window, cx),
        }
    }

    fn agent_card(&self, index: usize, width: f32, setting: Setting, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(project) = self.store.read(cx).projects.get(index).cloned() else { return div().into_any_element() };
        let key = project.key.clone();
        let title = self.title(&project.key, &project.name, t("agent.projects.name"), cx);
        let cell = self.cells.get(&project.key);
        let menu = self.overlay(&project.key, window, cx);
        let recycled = setting.recycled;
        let open_menu = {
            let (page, project) = (cx.weak_entity(), project.clone());

            move |_: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |this, cx| this.open_menu(&project, recycled, cx));
            }
        };
        let info = [Kind::Agent.label(), project.resolution.clone()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>();
        let white = rgb(0xFFFFFF);
        let card = Paper::new(format!("project-card-{}", project.key), width, title)
            .look(setting.look)
            .picked(setting.picked)
            .cover(first_cover(&self.store.read(cx).images, &project.covers))
            .info(info.join(" · "), when(&project.updated_at))
            .dimmed(self.removing.contains(&project.key));
        let card = match setting.on_pick {
            Some(pick) => card.on_open(move |window, cx| pick(window, cx)),
            None => {
                let card = card.menu(cell, t_with("agent.projects.options", &[("name", project.name.clone())]), menu, open_menu);
                if recycled { card } else { card.on_open(move |_, cx| nav::go_project(&key, cx)) }
            }
        };

        if project.ratio.contains(':') {
            card.tag(paper::ratio_glyph(&project.ratio, white), project.ratio.clone()).into_any_element()
        } else {
            card.tag(icon(Kind::Agent.glyph(), 14, white), Kind::Agent.label()).into_any_element()
        }
    }
}
