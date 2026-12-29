//! 画布上选用的结果可收藏或加入当前工作区的合集

use super::*;
use crate::canvas::media::{Asset, Scope};
use shotpoet_core::api::library::{Collection, CollectionSave};

#[derive(Default)]
pub(super) struct Catalog {
    items: Vec<Collection>,
    reading: Option<Task<()>>,
    failed: bool,
    active: Option<String>,
    menu: Option<(Asset, Entity<InputState>)>,
}

impl Catalog {
    pub(super) fn active(&self) -> Option<&Collection> {
        let key = self.active.as_deref()?;
        self.items.iter().find(|item| item.key == key)
    }

    pub(super) fn loading(&self) -> bool {
        self.reading.is_some()
    }

    pub(super) fn matching(&self, query: &str) -> impl Iterator<Item = &Collection> {
        let needle = query.trim().to_lowercase();
        self.items.iter().filter(move |item| needle.is_empty() || item.name.to_lowercase().contains(&needle))
    }
}

#[derive(Clone)]
enum Action {
    Favorite(bool),
    Create(String),
    Change { key: String, name: String, remove: bool },
}

enum Receipt {
    Saved,
    Favorite(Box<Result<Snapshot, Error>>),
}

impl Action {
    fn failure(&self) -> Error {
        Error::Server(self.failure_text())
    }

    fn failure_text(&self) -> String {
        t(match self {
            Self::Favorite(_) => "library.favoriteFailed",
            Self::Create(_) => "library.collections.createFailed",
            Self::Change { .. } => "library.collections.saveFailed",
        })
    }

    async fn prepare(&self, scope: &Scope, asset: &str) -> Result<(bool, Result<Snapshot, Error>), Error> {
        scope.profile().await?;
        let mut needed = true;
        if let Self::Change { key, name, remove } = self {
            let items = scope.client.collections().await?;
            let current = items
                .iter()
                .find(|item| item.key == *key && item.name == *name)
                .ok_or_else(|| Error::Server(t("canvasLibrary.collectionChanged")))?;
            needed = current.names.iter().any(|id| id == asset) == *remove;
        }
        Ok((needed, scope.snapshot().await))
    }

    async fn save(&self, scope: &Scope, id: &str) -> Result<(), Error> {
        let client = &scope.client;
        let mut save = CollectionSave { names: Some(vec![id.to_owned()]), ..Default::default() };
        match self {
            Self::Create(name) => {
                save.name = Some(name.clone());
                let created = client.create_collection(&save).await?;
                if created.key.is_empty() {
                    return Err(self.failure());
                }
            }
            Self::Change { key, remove, .. } => {
                save.remove = *remove;
                if client.update_collection(key, &save).await?.key != *key {
                    return Err(self.failure());
                }
            }
            Self::Favorite(on) => return client.set_favorite(id, *on).await,
        }
        Ok(())
    }

    /// 写入回执不明时只查询最终状态。新建合集按未出现过的标识、名称和素材共同核对
    async fn save_checked(&self, scope: &Scope, asset: &Asset, known: &[String]) -> Result<Receipt, Error> {
        match self.save(scope, &asset.id).await {
            Err(Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500.., .. }) => {}
            result => return result.map(|_| Receipt::Saved),
        }
        if matches!(self, Self::Favorite(_)) {
            return Ok(Receipt::Favorite(Box::new(scope.snapshot().await)));
        }
        let confirmed = scope.client.collections().await.map(|items| {
            items.iter().any(|item| match self {
                Self::Change { key, name, remove } => item.key == *key && item.name == *name && item.names.contains(&asset.id) != *remove,
                Self::Create(name) => item.name == *name && !known.contains(&item.key) && item.names.contains(&asset.id),
                Self::Favorite(_) => false,
            })
        });
        match confirmed {
            Ok(true) => Ok(Receipt::Saved),
            Err(error @ (Error::Unauthorized | Error::WorkspaceGone)) => Err(error),
            _ => Err(Error::Server(t("canvasLibrary.checkResult"))),
        }
    }
}

impl Canvas {
    pub(in crate::canvas::panels) fn open_collections(&mut self, asset: Asset, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.saving() || Asset::selected(self).as_ref() != Some(&asset) {
            return;
        }
        self.flush_inspector(cx);
        let query = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("canvasLibrary.findCollection")).validate(|s, _| s.chars().count() <= 120));
        cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.library.catalog.menu = Some((asset, query));
        self.panel = Some(Panel::Collections);
        self.focus.focus(window, cx);
        self.fetch_collections(cx);
        cx.notify();
    }

    pub(super) fn fetch_collections(&mut self, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.catalog.reading.is_some() {
            return;
        }
        let scope = Scope::new(self, cx);
        let client = scope.client.clone();
        self.library.catalog.failed = false;
        self.library.catalog.reading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.collections().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.library.catalog.reading = None;
                if !scope.current(this, cx) {
                    this.library.catalog = Default::default();
                    return;
                }
                let catalog = &mut this.library.catalog;
                match result {
                    Ok(Ok(items)) => {
                        catalog.items = items;
                        if catalog.active().is_none() {
                            catalog.active = None;
                        }
                    }
                    Ok(Err(Error::Unauthorized)) => {
                        this.library = Library::default();
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        return;
                    }
                    _ => {
                        catalog.items.clear();
                        catalog.failed = true;
                    }
                }
                if this.library.source == Source::Collections {
                    this.reset_resources(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::canvas) fn favorite_output(&mut self, asset: Asset, favorite: bool, cx: &mut Context<Self>) {
        self.update_library_asset(asset, Action::Favorite(favorite), cx);
    }

    fn update_library_asset(&mut self, asset: Asset, action: Action, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.saving() || Asset::selected(self).as_ref() != Some(&asset) {
            return;
        }
        let scope = Scope::new(self, cx);
        let known: Vec<_> = self
            .library
            .catalog
            .items
            .iter()
            .filter(|item| matches!(&action, Action::Create(name) if *name == item.name))
            .map(|item| item.key.clone())
            .collect();
        self.library.saving = Some(cx.spawn(async move |this, cx| {
            let (check, context, id) = (action.clone(), scope.clone(), asset.id.clone());
            let review =
                shotpoet_core::spawn(async move { check.prepare(&context, &id).await }).await.unwrap_or_else(|_| Err(action.failure()));
            let Ok(ready) = this.update(cx, |this, cx| {
                if !scope.current(this, cx) {
                    return Err(Error::WorkspaceGone);
                }
                let (needed, snapshot) = review?;
                asset.verify(this, snapshot, cx)?;
                if Asset::selected(this).as_ref() != Some(&asset) {
                    return Err(Error::Server(t("canvas.history.changed")));
                }
                Ok(needed)
            }) else {
                return;
            };
            let result = match ready {
                Ok(true) => {
                    let (save, context, current) = (action.clone(), scope.clone(), asset.clone());
                    shotpoet_core::spawn(async move { save.save_checked(&context, &current, &known).await })
                        .await
                        .unwrap_or_else(|_| Err(action.failure()))
                }
                Ok(false) => Ok(Receipt::Saved),
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                this.library.saving = None;
                if !scope.current(this, cx) {
                    this.cancel_close();
                    cx.notify();
                    return;
                }
                let result = result.and_then(|receipt| {
                    if let (Receipt::Favorite(snapshot), Action::Favorite(on)) = (receipt, &action) {
                        let snapshot = this.check_media_access(*snapshot, cx)?;
                        let confirmed = this.media_source(&snapshot, &asset.node).is_some_and(|node| {
                            Asset::from_node(node).as_ref() == Some(&asset) && (output(node)["favorite"] == true) == *on
                        });
                        if !confirmed {
                            this.load(true, cx);
                            return Err(Error::Server(t("canvasLibrary.checkResult")));
                        }
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => {
                        if let Action::Favorite(on) = action {
                            this.mark_favorite(&asset.id, on);
                        } else {
                            let remove = matches!(action, Action::Change { remove: true, .. });
                            toast::show(cx, t(if remove { "library.collections.removed" } else { "library.collections.added" }), true);
                            if this.panel == Some(Panel::Collections) {
                                this.panel = None;
                                this.anchor = None;
                            }
                            this.library.catalog.menu = None;
                            this.fetch_collections(cx);
                        }
                        if this.closing {
                            this.close(cx);
                        }
                    }
                    Err(error) => {
                        this.cancel_close();
                        if matches!(error, Error::Unauthorized) {
                            this.library = Library::default();
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                            return;
                        }
                        if !matches!(action, Action::Favorite(_)) {
                            this.fetch_collections(cx);
                        }
                        let message = match error {
                            Error::Status { status: 500.., .. } => action.failure_text(),
                            _ => crate::store::chat::failure_text(&error, &action.failure_text()),
                        };
                        toast::error(cx, message);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn mark_favorite(&mut self, id: &str, on: bool) {
        if self.library.reading.is_some() {
            self.library.favorite_writes.insert(id.to_owned(), on);
        }
        for item in self.library.files.iter_mut().filter(|item| item.id() == id) {
            item.output["favorite"] = json!(on);
        }
        visit_outputs(&mut self.nodes, |out| {
            if out["id"] == id {
                out["favorite"] = json!(on);
            }
        });
        self.revision += 1;
    }

    /// 资源库按来源全量读取。只同步成功返回的明确状态，读取期间已完成的收藏操作优先
    pub(super) fn sync_resource_metadata(&mut self, cx: &mut Context<Self>) {
        let lib = &mut self.library;
        let writes = std::mem::take(&mut lib.favorite_writes);
        let mut states = HashMap::new();
        for item in &mut lib.files {
            if let Some(&on) = writes.get(item.id()) {
                item.output["favorite"] = json!(on);
            }
            let source = if item.generation.is_empty() { Source::Uploaded } else { Source::Generated };
            if !lib.failed.contains(&source) {
                states.insert(item.id(), &item.output);
            }
        }
        let mut changed = false;
        let mut renamed = false;
        visit_outputs(&mut self.nodes, |out| {
            let Some(fresh) = states.get(text(&out["id"])) else { return };
            if fresh["favorite"].is_boolean() && fresh["favorite"] != out["favorite"] {
                out["favorite"] = fresh["favorite"].clone();
                changed = true;
            }
            for field in ["title", "label"] {
                if !text(&fresh[field]).is_empty() && fresh[field] != out[field] {
                    out[field] = fresh[field].clone();
                    renamed = true;
                }
            }
        });
        if changed || renamed {
            self.revision += 1;
        }
        if renamed {
            self.sync_clips(cx);
        }
    }
}

fn visit_outputs(nodes: &mut [Value], mut apply: impl FnMut(&mut Value)) {
    for node in nodes {
        if node["kind"] == "asset" {
            if let Some(out) = node.pointer_mut("/upload/output") {
                apply(out);
            }
        } else if let Some(outputs) = node.pointer_mut("/generation/outputs").and_then(Value::as_array_mut) {
            outputs.iter_mut().for_each(&mut apply);
        }
    }
}

impl Canvas {
    fn collection_status(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let catalog = &self.library.catalog;
        if catalog.reading.is_some() || self.library.saving() {
            return Some(div().p(px(8.)).t_caption().text_color(p.secondary).child(t("library.collections.loading")));
        }
        if catalog.failed {
            return Some(
                div().child(
                    button::outline("retry-collections", t("library.collections.loadFailed"))
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.fetch_collections(cx))),
                ),
            );
        }
        None
    }

    pub(in crate::canvas::panels) fn collection_actions(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let catalog = &self.library.catalog;
        let mut list = div().v_flex().gap(px(4.)).min_w_0().flex_none();
        let Some((asset, input)) = &catalog.menu else { return list };
        if Asset::selected(self).as_ref() != Some(asset) {
            return list.child(div().p(px(8.)).t_caption().text_color(p.warning).child(t("canvas.history.changed")));
        }
        if let Some(team) = &self.store.read(cx).account.workspace {
            list = list.child(
                div()
                    .px(px(8.))
                    .truncate()
                    .t_caption()
                    .text_color(p.secondary)
                    .child(t_with("canvasLibrary.teamShared", &[("team", team.name.clone())])),
            );
        }
        if let Some(status) = self.collection_status(p, cx) {
            return list.child(status);
        }
        let query = input.read(cx).value().trim().to_owned();
        list = list.child(ui::field::input(input, window, cx));
        for (index, item) in catalog.matching(&query).enumerate() {
            let remove = item.names.contains(&asset.id);
            let action = Action::Change { key: item.key.clone(), name: item.name.clone(), remove };
            let asset = asset.clone();
            list = list.child(
                row(("asset-collection", index), if remove { "check" } else { "nav-library" }, item.name.clone(), p)
                    .tooltip(ui::tooltip::text(item.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.update_library_asset(asset.clone(), action.clone(), cx);
                    })),
            );
        }
        let asset = asset.clone();
        let name = if query.is_empty() { t("library.collections.untitled") } else { query };
        list.child(row("create-collection", "plus", t_with("canvasLibrary.createCollection", &[("name", name.clone())]), p).on_click(
            cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.update_library_asset(asset.clone(), Action::Create(name.clone()), cx);
            }),
        ))
    }

    pub(super) fn choose_collections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.library.source = Source::Collections;
        self.library.catalog.active = None;
        self.clear_search(window, cx);
        self.fetch_collections(cx);
        self.reset_resources(cx);
    }

    pub(super) fn collection_picker(&self, p: Palette, cx: &Context<Self>) -> Div {
        if let Some(status) = self.collection_status(p, cx) {
            return status;
        }
        let mut list = div().id("library-collection-picker").v_flex().min_h_0().overflow_y_scroll();
        let query = self.library.query(cx);
        let mut count = 0usize;
        for item in self.library.catalog.matching(&query) {
            let key = item.key.clone();
            list = list.child(
                row(("library-collection", count), "nav-library", item.name.clone(), p)
                    .child(div().ml_auto().t_caption().text_color(p.tertiary).child(item.names.len().to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.library.catalog.active = Some(key.clone());
                        this.clear_search(window, cx);
                        this.reset_resources(cx);
                    })),
            );
            count += 1;
        }
        if count == 0 {
            let label =
                if query.is_empty() { t("canvasLibrary.emptyCollections") } else { t_with("library.empty.search", &[("query", query)]) };
            list = list.child(div().p(px(8.)).t_caption().text_color(p.secondary).child(label));
        }
        div().v_flex().min_h_0().child(list)
    }

    pub(super) fn collection_title(&self, name: String, p: Palette, cx: &Context<Self>) -> Div {
        div()
            .h_flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                tool("back-to-collections", "chevron-left", "common.back", false, p)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_collections(window, cx))),
            )
            .child(div().min_w_0().flex_1().truncate().t_body_strong().child(name))
    }
}
