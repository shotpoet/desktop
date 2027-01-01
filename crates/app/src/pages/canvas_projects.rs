//! 当前工作区的画布项目：读取、改名、关联与删除，以及项目卡；项目封面与 Agent 共用缩略图缓存

pub(crate) mod link;

use link::{CanvasLink, LinkEntry};
use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::{
    Client, Error,
    canvas_live::{Comment, Room},
    canvas_projects::{CanvasProject, LinkedProject},
};

use super::cards::{Setting, folder_entry, recycle_entry, restore_entry};
use super::widgets::{first_cover, rename_field};
use super::{nav, projects::Kind};
use crate::chat::time::{ago_of, now_millis};
use crate::i18n::{t, t_with};
use crate::store::{
    AppStore, OpenCanvas, SessionExpired,
    shelf::{Space, item_id},
    storyboard::failure_text,
};
use crate::theme::{ThemeExt, Typography};
use crate::ui::{
    dialog::{Confirm, confirm},
    icon,
    menu::{self, Entry, Item, MenuEvent, MenuView},
    paper::{self, Paper},
    popup::{Align, CellMap, Place, Side},
    toast,
};

pub struct CanvasProjects {
    store: Entity<AppStore>,
    projects: Vec<CanvasProject>,
    link: Entity<LinkEntry>,
    loading: Option<Task<()>>,
    reload_pending: bool,
    pub(super) failed: bool,
    agent_available: bool,
    writing: bool,
    menu: Option<(String, Entity<MenuView>)>,
    editing: Option<(String, Entity<InputState>)>,
    rename_drafts: HashMap<String, String>,
    cells: CellMap,
}

enum Change {
    Create,
    Rename { key: String, previous: String, name: String, keep_on_error: bool },
    ReviewDelete(CanvasProject),
    Delete(CanvasProject, Arc<[Comment]>),
    Purge(Vec<CanvasProject>),
    Link { key: String, previous: Option<String>, agent: Option<String> },
    OpenLinked { key: String, agent: String },
}

enum Update {
    Saved(CanvasProject),
    Review(Vec<Comment>),
    CommentsChanged,
    Deleted,
    /// 已删除的项目与第一个失败的原因
    Purged(Vec<String>, Option<Error>),
    Open,
    Changed(Vec<CanvasProject>),
}

fn linked_key(project: &CanvasProject) -> Option<&str> {
    project.agent.as_ref().map(|linked| linked.key.as_str())
}

impl Change {
    // 关联和评论变动不更新画布时间，删除时分别核对
    fn matches(&self, project: &CanvasProject) -> bool {
        match self {
            Self::Create | Self::Purge(_) => true,
            Self::ReviewDelete(before) | Self::Delete(before, _) => {
                before.key == project.key
                    && before.board == project.board
                    && before.updated_at == project.updated_at
                    && before.nodes == project.nodes
                    && before.name == project.name
                    && linked_key(before) == linked_key(project)
            }
            Self::Rename { key, previous, .. } => *key == project.key && *previous == project.name,
            Self::Link { key, previous, .. } => *key == project.key && linked_key(project) == previous.as_deref(),
            Self::OpenLinked { key, agent } => *key == project.key && linked_key(project) == Some(agent.as_str()),
        }
    }

    async fn comments(client: Arc<Client>, project: &CanvasProject) -> Result<Vec<Comment>, Error> {
        if project.board.is_empty() {
            return Ok(Vec::new());
        }
        Room::new(client, &project.board, "").comments().await
    }

    async fn apply(&self, client: Arc<Client>) -> Result<Update, Error> {
        if let Self::Purge(projects) = self {
            let (mut done, mut failed) = (Vec::new(), None);
            for project in projects {
                match client.delete_canvas_project(&project.key).await {
                    Ok(_) => done.push(project.key.clone()),
                    Err(error) => {
                        failed = Some(error);
                        break;
                    }
                }
            }
            return Ok(Update::Purged(done, failed));
        }
        if !matches!(self, Self::Create) {
            let current = client.canvas_projects().await?;
            if !current.iter().any(|project| self.matches(project)) {
                return Ok(Update::Changed(current));
            }
        }
        match self {
            Self::Create => client.create_canvas_project(&t("agent.projects.untitled")).await.map(Update::Saved),
            Self::Rename { key, name, .. } => client.rename_canvas_project(key, name).await.map(Update::Saved),
            Self::ReviewDelete(before) => Self::comments(client, before).await.map(Update::Review),
            Self::Delete(before, comments) => {
                if Self::comments(client.clone(), before).await?.as_slice() != comments.as_ref() {
                    return Ok(Update::CommentsChanged);
                }
                client.delete_canvas_project(&before.key).await.map(|_| Update::Deleted)
            }
            Self::Link { key, agent, .. } => client.link_canvas_project(key, agent.as_deref()).await.map(Update::Saved),
            Self::OpenLinked { .. } => Ok(Update::Open),
            Self::Purge(_) => Ok(Update::Purged(Vec::new(), None)),
        }
    }

    fn error(&self) -> &'static str {
        match self {
            Self::Create => "canvas.projects.createFailed",
            Self::Rename { .. } => "canvas.projects.renameFailed",
            Self::ReviewDelete(_) | Self::Delete(..) | Self::Purge(_) => "canvas.projects.deleteFailed",
            Self::Link { agent: Some(_), .. } => "canvas.projects.linkFailed",
            Self::Link { agent: None, .. } => "canvas.projects.unlinkFailed",
            Self::OpenLinked { .. } => "canvas.projects.loadFailed",
        }
    }
}

impl CanvasProjects {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            let available = store.read(cx).agent_available();
            if this.agent_available != available {
                this.agent_available = available;
                this.menu = None;
            }
            cx.notify();
        })
        .detach();

        let site = store.read(cx).client.site().clone();
        let link = cx.new(|_| LinkEntry::new(&site));
        cx.subscribe(&link, |this, _, entry: &CanvasLink, cx| {
            if !this.writing {
                this.store.update(cx, |_, cx| cx.emit(entry.clone()));
            }
        })
        .detach();
        let mut this = Self {
            link,
            agent_available: store.read(cx).agent_available(),
            store,
            projects: Vec::new(),
            loading: None,
            reload_pending: false,
            failed: false,
            writing: false,
            menu: None,
            editing: None,
            rename_drafts: HashMap::new(),
            cells: CellMap::default(),
        };
        this.reload(cx);
        this
    }

    pub fn saving(&self) -> bool {
        self.writing
    }

    pub(crate) fn name_draft_project(&self, cx: &App) -> Option<&str> {
        self.projects.iter().find_map(|project| {
            if self.rename_drafts.contains_key(&project.key) {
                return Some(project.name.as_str());
            }
            let (_, input) = self.editing.as_ref().filter(|(key, _)| *key == project.key)?;
            let value = input.read(cx).value();
            let name = value.trim();
            (!name.is_empty() && name != project.name).then_some(project.name.as_str())
        })
    }

    pub fn projects(&self) -> &[CanvasProject] {
        &self.projects
    }

    pub fn create(&mut self, cx: &mut Context<Self>) {
        let start = &self.store.read(cx).start;
        if self.writing || start.creating || start.sending {
            return;
        }
        self.store.update(cx, |store, cx| {
            store.start.creating = true;
            cx.notify();
        });
        self.write(Change::Create, cx);
    }

    pub(super) fn project_card(
        &self,
        index: usize,
        width: f32,
        setting: Setting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.projects.get(index) {
            Some(project) => self.card(project, width, setting, window, cx),
            None => div().into_any_element(),
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// 打开画布链接的弹窗
    pub(crate) fn link(&self) -> Entity<LinkEntry> {
        self.link.clone()
    }

    /// 从云端删除多个画布项目，跳过确认后有变化的项目
    pub(super) fn purge(&mut self, keys: &[String], cx: &mut Context<Self>) {
        let projects = self.projects.iter().filter(|project| keys.contains(&project.key)).cloned().collect::<Vec<_>>();
        if !projects.is_empty() {
            self.write(Change::Purge(projects), cx);
        }
    }

    fn show_projects(&mut self, projects: Vec<CanvasProject>, cx: &mut Context<Self>) {
        self.failed = false;
        self.rename_drafts.retain(|key, draft| projects.iter().any(|item| item.key == *key && item.name != *draft));
        if self.editing.as_ref().is_some_and(|(key, _)| !projects.iter().any(|item| item.key == *key)) {
            self.editing = None;
        }
        self.projects = projects;
        let paths = self.projects.iter().flat_map(|project| project.covers.iter().filter_map(|out| out.image.clone())).collect();
        self.store.update(cx, |store, cx| store.prefetch_paths(paths, cx));
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() || self.writing {
            self.reload_pending = true;
            return;
        }
        self.reload_pending = false;
        let source = self.store.read(cx).client.clone();
        if source.workspace_gone() {
            return;
        }
        self.failed = false;
        cx.notify();

        self.loading = Some(cx.spawn(async move |this, cx| {
            let client = source.clone();
            let result = shotpoet_core::spawn(async move {
                match client.canvas_projects().await {
                    Err(Error::Network(_) | Error::Status { status: 502..=504, .. }) => {
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        client.canvas_projects().await
                    }
                    result => result,
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = None;
                if source.workspace_gone() || !Arc::ptr_eq(&source, &this.store.read(cx).client) {
                    return;
                }
                // 离开画布时可能仍在读取进入前的列表，合并这段时间的刷新请求并丢弃旧响应
                if this.reload_pending && !matches!(&result, Ok(Err(Error::Unauthorized))) {
                    this.reload(cx);
                    return;
                }
                match result {
                    Ok(Ok(projects)) => this.show_projects(projects, cx),
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => this.failed = true,
                }
                cx.notify();
            });
        }));
    }

    pub fn open(&self, slug: String, cx: &mut Context<Self>) {
        self.open_project(slug, false, cx);
    }

    fn open_project(&self, slug: String, created: bool, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        let Some(mut target) = OpenCanvas::new(slug, Vec::new()) else {
            return toast::error(cx, t("canvas.board.loadFailed"));
        };
        target.created = created;
        self.store.update(cx, |_, cx| cx.emit(target));
    }

    fn write(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.writing
            || (matches!(change, Change::OpenLinked { .. } | Change::Link { agent: Some(_), .. }) && !self.store.read(cx).agent_available())
        {
            return;
        }
        self.reload_pending |= self.loading.take().is_some();
        let creating = matches!(change, Change::Create);
        let navigation = self.store.read(cx).start.navigation;
        self.menu = None;
        self.writing = true;
        cx.notify();
        let source = self.store.read(cx).client.clone();
        cx.spawn(async move |this, cx| {
            let client = source.clone();
            let result = shotpoet_core::spawn(async move {
                let result = change.apply(client).await;
                (change, result)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.writing = false;
                if creating {
                    this.store.update(cx, |store, cx| {
                        store.start.creating = false;
                        cx.notify();
                    });
                }
                if source.workspace_gone() || !Arc::ptr_eq(&source, &this.store.read(cx).client) {
                    return;
                }
                if this.reload_pending && !matches!(&result, Ok((_, Err(Error::Unauthorized)))) {
                    this.reload(cx);
                }
                cx.notify();
                let Ok((change, result)) = result else {
                    return toast::error(cx, t("canvas.projects.loadFailed"));
                };
                match result {
                    Ok(Update::Saved(project)) => {
                        this.editing = None;
                        if matches!(change, Change::Rename { .. }) {
                            this.rename_drafts.remove(&project.key);
                        }
                        if matches!(change, Change::Link { .. }) {
                            if let Some(item) = this.projects.iter_mut().find(|item| item.key == project.key) {
                                *item = project;
                            }
                        } else {
                            if creating && this.store.read(cx).start.navigation == navigation {
                                this.open_project(project.slug.clone(), true, cx);
                            }
                            this.projects.retain(|item| item.key != project.key);
                            this.projects.insert(0, project);
                        }
                    }
                    Ok(Update::Review(comments)) => {
                        if let Change::ReviewDelete(before) = change
                            && this.store.read(cx).start.navigation == navigation
                            && crate::ui::dialog::current(cx).is_none()
                        {
                            this.confirm_delete(before, comments.into(), cx);
                        }
                    }
                    Ok(Update::CommentsChanged) => toast::error(cx, t("canvasCollab.commentsChanged")),
                    Ok(Update::Deleted) => {
                        if let Change::Delete(before, _) = change {
                            this.rename_drafts.remove(&before.key);
                            this.projects.retain(|item| item.key != before.key);
                            this.store.update(cx, |store, cx| store.forget_item(&item_id(Kind::Canvas, &before.key), cx));
                        }
                    }
                    Ok(Update::Purged(keys, error)) => {
                        this.projects.retain(|item| !keys.contains(&item.key));
                        this.store.update(cx, |store, cx| {
                            for key in &keys {
                                store.forget_item(&item_id(Kind::Canvas, key), cx);
                            }
                        });
                        if let Some(error) = error {
                            toast::error(cx, failure_text(&error, &t("canvas.projects.deleteFailed")));
                        }
                    }
                    Ok(Update::Changed(projects)) => {
                        this.editing = None;
                        this.show_projects(projects, cx);
                        let message = match change {
                            Change::Rename { key, name, .. } => {
                                let Some(project) = this.projects.iter().find(|item| item.key == key) else {
                                    return toast::error(cx, t("canvasCollab.projectChanged"));
                                };
                                if name == project.name {
                                    this.rename_drafts.remove(&key);
                                    return;
                                }
                                this.rename_drafts.insert(key, name);
                                "canvas.history.renameConflict"
                            }
                            Change::Link { .. } | Change::OpenLinked { .. } => "canvasCollab.linkChanged",
                            _ => "canvasCollab.projectChanged",
                        };
                        toast::error(cx, t(message));
                    }
                    Ok(Update::Open) => {
                        if let Change::OpenLinked { agent, .. } = change
                            && this.store.read(cx).project.is_none()
                            && this.store.read(cx).agent_available()
                        {
                            nav::go_project(&agent, cx);
                        }
                    }
                    Err(Error::Unauthorized) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    Err(error) => {
                        if !matches!(change, Change::Rename { keep_on_error: true, .. }) {
                            this.editing = None;
                        }
                        if this.loading.is_none()
                            && matches!(error, Error::Network(_) | Error::Decode(_) | Error::Status { status: 404 | 408 | 500.., .. })
                        {
                            this.reload(cx);
                        }
                        toast::error(cx, failure_text(&error, &t(change.error())));
                    }
                }
            });
        })
        .detach();
    }

    fn rename(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing || self.loading.is_some() {
            return;
        }
        let Some(project) = self.projects.iter().find(|item| item.key == key) else { return };
        let previous = project.name.clone();
        let draft = self.rename_drafts.get(key);
        let restored = draft.is_some();
        let name = draft.unwrap_or(&previous).clone();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name).validate(|text, _| text.chars().count() <= 120));
        cx.subscribe_in(&input, window, move |this, source, event: &InputEvent, _, cx| {
            if this.writing || !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                return;
            }
            let Some((key, _)) = this.editing.as_ref().filter(|(_, current)| current == source) else { return };
            let name = source.read(cx).value().trim().to_owned();
            let submit = matches!(event, InputEvent::PressEnter { .. });
            if name.is_empty() || name == previous || this.projects.iter().any(|project| project.key == *key && project.name == name) {
                this.rename_drafts.remove(key);
                this.editing = None;
                cx.notify();
            } else if restored && !submit {
                // 重新打开的草稿只在按回车时提交
                this.rename_drafts.insert(key.clone(), name);
                this.editing = None;
                cx.notify();
            } else {
                this.write(Change::Rename { key: key.clone(), previous: previous.clone(), name, keep_on_error: submit }, cx);
            }
        })
        .detach();
        self.menu = None;
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.editing = Some((key.to_owned(), input));
        cx.notify();
    }

    fn confirm_delete(&self, before: CanvasProject, comments: Arc<[Comment]>, cx: &mut Context<Self>) {
        let count: usize = comments.iter().map(|thread| 1 + thread.replies.len()).sum();
        let page = cx.weak_entity();
        let client = self.store.read(cx).client.clone();
        confirm(
            cx,
            Confirm {
                title: t("canvas.projects.delete").into(),
                text: t_with("canvas.projects.deleteText", &[("name", before.name.clone()), ("count", count.to_string())]).into(),
                ok: t("common.delete").into(),
                danger: true,
                on_ok: Rc::new(move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        if !client.workspace_gone() && Arc::ptr_eq(&client, &this.store.read(cx).client) {
                            this.write(Change::Delete(before.clone(), comments.clone()), cx);
                        }
                    });
                }),
            },
        );
    }

    fn menu(&mut self, key: &str, recycled: bool, cx: &mut Context<Self>) {
        if self.writing || self.loading.is_some() {
            return;
        }
        if self.menu.as_ref().is_some_and(|(owner, _)| owner == key) {
            self.menu = None;
            cx.notify();
            return;
        }
        let Some(project) = self.projects.iter().find(|item| item.key == key) else { return };
        let page = cx.entity().downgrade();
        let edit = {
            let (page, key) = (page.clone(), key.to_owned());
            Item::new(t("canvas.projects.rename"), move |window, cx| {
                let _ = page.update(cx, |this, cx| this.rename(&key, window, cx));
            })
            .icon("edit")
        };
        let item = item_id(Kind::Canvas, key);
        let mut entries = vec![Entry::Item(edit)];
        let store = self.store.read(cx);
        if let Some(linked) = &project.agent {
            let (page, key, agent) = (page.clone(), key.to_owned(), linked.key.clone());
            if store.agent_available() {
                let (open_page, open_key, open_agent) = (page.clone(), key.clone(), agent.clone());
                entries.push(Entry::Item(
                    Item::new(t_with("canvas.projects.openLinked", &[("name", linked.name.clone())]), move |_, cx| {
                        let _ = open_page
                            .update(cx, |this, cx| this.write(Change::OpenLinked { key: open_key.clone(), agent: open_agent.clone() }, cx));
                    })
                    .icon("nav-agent"),
                ));
            }
            entries.push(Entry::Item(
                Item::new(t("canvas.projects.unlink"), move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        this.write(Change::Link { key: key.clone(), previous: Some(agent.clone()), agent: None }, cx)
                    });
                })
                .icon("nav-agent"),
            ));
        } else if store.agent_available() {
            let (page, key, client) = (page.clone(), key.to_owned(), store.client.clone());
            entries.push(Entry::Submenu {
                icon: Some("nav-agent"),
                label: t("canvas.projects.link").into(),
                trail: None,
                width: 240.,
                entries: vec![Entry::Custom(Rc::new(move |window, cx, _| {
                    window
                        .use_keyed_state("canvas-link", cx, |_, cx| {
                            let mut list = LinkTargets { page: page.clone(), key: key.clone(), client: client.clone(), targets: None };
                            list.load(cx);
                            list
                        })
                        .into_any_element()
                }))],
            });
        }
        if recycled {
            let before = project.clone();
            let purge = Item::new(t("desktop.recycle.purge"), move |_, cx| {
                let _ = page.update(cx, |this, cx| this.write(Change::ReviewDelete(before.clone()), cx));
            })
            .icon("delete");
            entries = vec![restore_entry(&self.store, item), Entry::Separator, Entry::Item(purge)];
        } else {
            entries.insert(1, folder_entry(&self.store, Space::Projects, &item, cx));
            entries.extend([Entry::Separator, recycle_entry(&self.store, item)]);
        }
        let menu = cx.new(|_| MenuView::new(entries, 244.));
        cx.subscribe(&menu, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((key.to_owned(), menu));
        cx.notify();
    }

    fn card(&self, project: &CanvasProject, width: f32, setting: Setting, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let key = &project.key;
        let cell = self.cells.get(key);
        let title = if let Some((_, input)) = self.editing.as_ref().filter(|(owner, _)| owner == key) {
            div()
                .when(self.writing, |el| el.opacity(0.6))
                .child(rename_field(
                    input,
                    t("canvas.projects.name"),
                    p,
                    cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" && !this.writing {
                            cx.stop_propagation();
                            if let Some((key, _)) = this.editing.take() {
                                this.rename_drafts.remove(&key);
                            }
                            cx.notify();
                        }
                    }),
                ))
                .into_any_element()
        } else if self.rename_drafts.contains_key(key) {
            let owner = key.clone();

            div()
                .h_flex()
                .items_center()
                .gap(px(6.))
                .child(div().min_w_0().truncate().child(project.name.clone()))
                .child(
                    div()
                        .id(SharedString::from(format!("canvas-rename-{key}")))
                        .flex_none()
                        .t_caption()
                        .text_color(p.warning)
                        .child(t("canvas.labels.draft"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| this.rename(&owner, window, cx))),
                )
                .into_any_element()
        } else {
            paper::title(project.name.clone())
        };
        let menu = self.menu.as_ref().filter(|(owner, _)| owner == key).map(|(_, view)| {
            let page = cx.entity().downgrade();

            menu::show(window, cx, view, cell.get(), Place::new(Side::Below, Align::End, 4.), move |_, cx| {
                let _ = page.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
        });
        let (page, slug, menu_page, menu_key) = (cx.weak_entity(), project.slug.clone(), cx.weak_entity(), key.clone());
        let mut info = vec![t_with("canvas.projects.nodes", &[("count", project.nodes.to_string())])];
        if let Some(agent) = &project.agent {
            info.push(t_with("canvas.projects.linked", &[("name", agent.name.clone())]));
        }
        let updated = if project.updated_at > 0 {
            ago_of((now_millis() - project.updated_at).max(0) / 1000, project.updated_at)
        } else {
            String::new()
        };

        let recycled = setting.recycled;
        let card = Paper::new(format!("canvas-card-{key}"), width, title)
            .look(setting.look)
            .picked(setting.picked)
            .cover(first_cover(&self.store.read(cx).images, &project.covers))
            .tag(icon(Kind::Canvas.glyph(), 14, rgb(0xFFFFFF)), Kind::Canvas.label())
            .info(info.join(" · "), updated);

        match setting.on_pick {
            Some(pick) => card.on_open(move |window, cx| pick(window, cx)),
            None => {
                let card = card.menu(cell, t_with("canvas.projects.options", &[("name", project.name.clone())]), menu, move |_, cx| {
                    let _ = menu_page.update(cx, |this, cx| this.menu(&menu_key, recycled, cx));
                });
                match recycled {
                    true => card,
                    false => card.on_open(move |_, cx| {
                        let _ = page.update(cx, |this, cx| this.open(slug.clone(), cx));
                    }),
                }
            }
        }
        .into_any_element()
    }
}

/// 展开关联菜单时读取当前工作区里尚未关联画布的 Agent 项目
struct LinkTargets {
    page: WeakEntity<CanvasProjects>,
    key: String,
    client: Arc<Client>,
    targets: Option<Result<Vec<LinkedProject>, Error>>,
}

impl LinkTargets {
    fn load(&mut self, cx: &mut Context<Self>) {
        self.targets = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(result) = shotpoet_core::spawn(async move { client.agent_link_targets().await }).await {
                let _ = this.update(cx, |this, cx| {
                    this.targets = Some(result);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for LinkTargets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let label = |key| div().p(px(8.)).t_body().text_color(p.tertiary).child(t(key)).into_any_element();
        match &self.targets {
            None => label("canvas.addTo.loading"),
            Some(Err(_)) => menu::row("link-retry", p, false)
                .child(t("canvas.addTo.loadFailed"))
                .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
                .into_any_element(),
            Some(Ok(targets)) if targets.is_empty() => label("canvas.projects.noLinkable"),
            Some(Ok(targets)) => div()
                .id("link-targets")
                .max_h(px(400.))
                .overflow_y_scroll()
                .children(targets.iter().enumerate().map(|(i, agent)| {
                    let id = agent.key.clone();
                    menu::row(("link-agent", i), p, false).child(div().truncate().child(agent.name.clone())).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let _ = this.page.update(cx, |page, cx| {
                                page.write(Change::Link { key: this.key.clone(), previous: None, agent: Some(id.clone()) }, cx);
                            });
                        },
                    ))
                }))
                .into_any_element(),
        }
    }
}
