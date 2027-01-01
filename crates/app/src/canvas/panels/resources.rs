//! 画布资源库与角色库。放置、替换和连线共用同一份素材索引

use super::*;
use crate::store::assets::thumb;

mod characters;
mod collections;
mod editor;
mod look;
mod view;

use editor::{Editor, Pick};

const PAGE: usize = 60;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Source {
    Project,
    #[default]
    Generated,
    Uploaded,
    Favorites,
    Collections,
}

#[derive(Clone)]
pub(in crate::canvas) struct Item {
    pub(in crate::canvas) output: Value,
    generation: String,
    pub(in crate::canvas) ai_generated: bool,
    chosen: usize,
    pub(in crate::canvas) kind: String,
    pub(in crate::canvas) name: String,
    search: String,
    agent: String,
    created: i64,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn file(value: &Value) -> Option<&str> {
    value.as_str().filter(|path| path.starts_with("/api/"))
}

impl Item {
    pub(in crate::canvas) fn id(&self) -> &str {
        text(&self.output["id"])
    }

    fn original(&self) -> Option<&str> {
        file(&self.output["file"]).or_else(|| file(&self.output[self.kind.as_str()]))
    }

    pub(in crate::canvas) fn cover(&self) -> Option<String> {
        let url = file(&self.output["image"]).or_else(|| (self.kind == "image").then(|| self.original()).flatten())?;
        Some(thumb(url, 240))
    }

    fn entry(&self) -> Value {
        if self.generation.is_empty() {
            json!({"kind":"asset","asset":self.id()})
        } else {
            json!({"kind":"generation","generation":self.generation,"chosen":self.chosen})
        }
    }

    pub(in crate::canvas) fn input(&self) -> Value {
        json!({"entry":self.entry(), "id":self.id(), "media":self.kind, "width":self.output["width"], "height":self.output["height"]})
    }

    pub(in crate::canvas) fn bytes(&self) -> u64 {
        self.output["storageBytes"].as_u64().unwrap_or_default()
    }

    fn from_output(owner: &Value, output: &Value, index: usize, generated: bool) -> Option<Self> {
        let id = text(&output["id"]);
        let kind = output["kind"].as_str().unwrap_or(text(&owner["kind"]));
        if id.is_empty()
            || !matches!(kind, "image" | "video" | "audio")
            || !output["deletedAt"].is_null()
            || output["pending"] == true
            || (generated && (output["status"] != "succeeded" || key(owner).is_empty()))
        {
            return None;
        }
        let name = edit::display_name(output).or_else(|| owner["title"].as_str().filter(|s| !s.is_empty())).unwrap_or(id);
        let prompt = array(&owner["prompt"]).iter().map(|piece| piece.as_str().unwrap_or(text(&piece["text"]))).collect::<String>();
        let created = chrono::DateTime::parse_from_rfc3339(text(&owner["createdAt"]))
            .ok()
            .map(|date| date.timestamp_millis())
            .or_else(|| owner["createdAt"].as_i64())
            .unwrap_or_default();
        let item = Self {
            ai_generated: generated || owner["aiGenerated"] == true || output["aiGenerated"] == true,
            output: output.clone(),
            generation: if generated { key(owner).to_owned() } else { String::new() },
            chosen: index,
            kind: kind.to_owned(),
            name: name.to_owned(),
            search: format!("{name} {id} {} {} {prompt} {}", text(&output["title"]), text(&owner["title"]), text(&owner["model"]))
                .to_lowercase(),
            agent: key(&owner["agent"]).to_owned(),
            created,
        };
        (item.original().is_some() || output["location"] == "local").then_some(item)
    }

    fn from_character(media: &Value, name: String) -> Option<Self> {
        let mut item = Self::from_output(media, &media["file"], media["output"].as_u64().unwrap_or_default() as usize, false)?;
        item.generation = text(&media["generation"]).to_owned();
        item.ai_generated |= !item.generation.is_empty();
        item.name = name;
        Some(item)
    }
}

struct Grab {
    item: Item,
    start: XY,
    current: Option<XY>,
}

#[derive(Default)]
pub(in crate::canvas) struct Library {
    pub(in crate::canvas) replacement: Option<media::Replacement>,
    files: Vec<Item>,
    project: HashSet<String>,
    failed: Vec<Source>,
    reading: Option<Task<()>>,
    favorite_writes: HashMap<String, bool>,
    source: Source,
    catalog: collections::Catalog,
    kind: &'static str,
    search: Option<Entity<InputState>>,
    count: usize,
    scroll: ScrollHandle,
    characters: Vec<Value>,
    speech: Vec<Value>,
    show_characters: bool,
    character_error: bool,
    loading_characters: Option<Task<()>>,
    editor: Option<Editor>,
    picture: Option<look::Picture>,
    saving: Option<Task<()>>,
    preview: Option<Task<()>>,
    grab: Option<Grab>,
}

impl Library {
    pub(in crate::canvas) fn mention_entry(media: &Value) -> Option<Value> {
        Item::from_character(media, String::new()).map(|item| item.input())
    }

    pub(in crate::canvas) fn reference_files<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a Item> {
        self.prompt_files(query).filter(|item| matches!(item.kind.as_str(), "image" | "video"))
    }

    pub(in crate::canvas) fn prompt_files<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a Item> {
        self.files.iter().filter(move |item| {
            let source = if item.generation.is_empty() { Source::Uploaded } else { Source::Generated };
            !self.failed.contains(&source) && item.original().is_some() && (query.is_empty() || item.search.contains(query))
        })
    }

    pub(in crate::canvas) fn reference_status(&self) -> Option<&'static str> {
        if self.reading.is_some() {
            Some("canvas.addTo.loading")
        } else if self.unread() {
            Some("canvasAgent.composer.loadFailed")
        } else {
            None
        }
    }

    pub(in crate::canvas) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    pub(in crate::canvas) fn reading(&self) -> bool {
        self.reading.is_some()
    }

    /// 生成记录或上传的文件没有读到
    pub(in crate::canvas) fn unread(&self) -> bool {
        self.failed.iter().any(|source| matches!(source, Source::Uploaded | Source::Generated))
    }

    pub(in crate::canvas) fn dirty(&self, cx: &App) -> bool {
        self.editor.as_ref().is_some_and(|edit| edit.dirty(cx))
    }

    pub(in crate::canvas) fn collect_text(&self, notes: &mut guest::Notes, cx: &App) {
        if let Some(editor) = self.editor.as_ref().filter(|editor| editor.dirty(cx)) {
            editor.collect_text(notes, cx);
        }
    }

    fn reset_page(&mut self) {
        self.preview = None;
        self.count = PAGE;
        self.scroll = ScrollHandle::new();
    }

    fn query(&self, cx: &App) -> String {
        self.search.as_ref().map(|s| s.read(cx).value().trim().to_lowercase()).unwrap_or_default()
    }

    fn tab(&self, panel: Panel) -> bool {
        panel == Panel::Library && self.show_characters
    }

    fn picker(&self, panel: Panel) -> Option<Pick> {
        self.editor.as_ref().filter(|_| self.tab(panel)).and_then(|edit| edit.picking)
    }

    fn failed(&self) -> bool {
        self.failed.iter().any(|source| match self.source {
            Source::Project => true,
            Source::Favorites | Source::Collections => *source != Source::Project,
            _ => *source == self.source,
        })
    }
}

impl Canvas {
    pub(super) fn open_resources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Replace) {
            self.library.replacement = None;
        }
        self.library.grab = None;
        self.library.picture = None;
        if self.library.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("library.search")));
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.reset_resources(cx);
                }
            })
            .detach();
            self.library.search = Some(input);
        }
        self.reset_resources(cx);
        self.fetch_resources(cx);
        if self.panel.is_some_and(|panel| self.library.tab(panel)) {
            self.fetch_characters(cx);
        } else if self.library.source == Source::Collections {
            self.fetch_collections(cx);
        }
    }

    fn reset_resources(&mut self, cx: &mut Context<Self>) {
        self.library.reset_page();
        self.load_thumbnails(cx);
        cx.notify();
    }

    fn resource_kind(&self, panel: Panel) -> &str {
        if panel == Panel::Replace {
            return self.library.replacement.as_ref().map(media::Replacement::kind).unwrap_or_default();
        }
        match self.library.picker(panel) {
            Some(Pick::Look) => "image",
            Some(Pick::Sample) => "audio",
            _ => self.library.kind,
        }
    }

    fn resource_items(&self, panel: Panel, cx: &App) -> Vec<&Item> {
        let lib = &self.library;
        let mut scope = HashSet::new();
        if lib.source == Source::Project {
            if self.agent_enabled(cx) && self.title.linked.is_some() {
                scope.extend(lib.project.iter().map(String::as_str));
            }
            for node in &self.nodes {
                scope.insert(key(&node["generation"]));
                scope.insert(text(&node["upload"]["output"]["id"]));
                scope.extend(array(&node["versions"]).iter().filter_map(Value::as_str));
            }
            scope.remove("");
        }
        let kind = self.resource_kind(panel);
        let query = lib.query(cx);
        let names: HashSet<_> = if lib.source == Source::Collections {
            lib.catalog.active().into_iter().flat_map(|collection| collection.names.iter().map(String::as_str)).collect()
        } else {
            HashSet::new()
        };
        let linked = self.title.linked.as_ref().filter(|_| self.agent_enabled(cx)).map(|project| project.key.as_str());
        lib.files
            .iter()
            .filter(|item| {
                (kind.is_empty() || item.kind == kind)
                    && (query.is_empty() || item.search.contains(&query))
                    && match lib.source {
                        Source::Project => {
                            scope.contains(item.id())
                                || scope.contains(item.generation.as_str())
                                || (!item.agent.is_empty() && linked == Some(item.agent.as_str()))
                        }
                        Source::Generated => !item.generation.is_empty(),
                        Source::Uploaded => item.generation.is_empty(),
                        Source::Favorites => item.output["favorite"] == true,
                        Source::Collections => names.contains(item.id()),
                    }
            })
            .collect()
    }

    pub(in crate::canvas) fn fetch_resources(&mut self, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.library.reading.is_some() {
            return;
        }
        self.library.favorite_writes.clear();
        let scope = media::Scope::new(self, cx);
        let client = scope.client.clone();
        let epoch = self.access_epoch;
        let link = self.title.linked.as_ref().filter(|_| self.agent_enabled(cx)).map(|p| p.key.clone());
        let path = link.as_ref().map(|_| self.endpoint("assets"));
        self.library.reading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let assets = async {
                    match path {
                        Some(path) => client.get::<Value>(&path).await,
                        None => Ok(Value::Null),
                    }
                };
                tokio::join!(client.get::<Value>("/api/generations"), client.get::<Value>("/api/uploads"), assets)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                this.library.reading = None;
                if !scope.current(this, cx) {
                    return;
                }
                let linked = this.agent_enabled(cx) && link.is_some() && this.title.linked.as_ref().map(|p| &p.key) == link.as_ref();
                let lib = &mut this.library;
                lib.project.clear();
                lib.failed.clear();
                if let Ok((made, uploads, assets)) = result {
                    for result in [&made, &uploads, &assets] {
                        if matches!(result, Err(Error::Unauthorized)) {
                            this.library = Library::default();
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                            return;
                        }
                    }
                    if let Ok(records) = made {
                        lib.files.retain(|item| item.generation.is_empty());
                        for g in array(&records) {
                            lib.files
                                .extend(array(&g["outputs"]).iter().enumerate().filter_map(|(i, out)| Item::from_output(g, out, i, true)));
                        }
                    } else {
                        lib.failed.push(Source::Generated);
                    }
                    if let Ok(entries) = uploads {
                        lib.files.retain(|item| !item.generation.is_empty());
                        lib.files.extend(array(&entries).iter().filter_map(|up| Item::from_output(up, &up["output"], 0, false)));
                    } else {
                        lib.failed.push(Source::Uploaded);
                    }
                    if linked && let Ok(assets) = assets {
                        lib.project =
                            array(&assets["assets"]).iter().filter_map(|asset| asset["file"]["id"].as_str().map(str::to_owned)).collect();
                    } else if linked {
                        lib.failed.push(Source::Project);
                    }
                    lib.files.sort_by_key(|item| std::cmp::Reverse(item.created));
                    let mut ids = HashSet::new();
                    lib.files.retain(|item| ids.insert(item.id().to_owned()));
                    this.sync_resource_metadata(cx);
                } else {
                    lib.failed.extend([Source::Generated, Source::Uploaded]);
                }
                this.load_thumbnails(cx);
                this.load_mention_thumbnails(cx);
                this.load_chat_thumbnails(cx);
                this.load_prompt_images(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn load_thumbnails(&self, cx: &mut Context<Self>) {
        let Some(panel @ (Panel::Add | Panel::Library | Panel::Inputs | Panel::Replace)) = self.panel else { return };
        if !self.owner() || self.denied {
            return;
        }
        let paths = if panel == Panel::Add {
            self.addition_covers(cx)
        } else if self.library.tab(panel) && self.library.picker(panel).is_none() {
            self.library
                .characters
                .iter()
                .flat_map(|character| array(&character["looks"]))
                .filter_map(|look| {
                    let output = &look["media"]["file"];
                    file(&output["image"]).or_else(|| file(&output["file"])).map(|path| thumb(path, 240))
                })
                .collect()
        } else {
            self.resource_items(panel, cx).into_iter().take(self.library.count).filter_map(Item::cover).collect()
        };
        self.store.update(cx, |s, cx| s.ensure_images(paths, cx));
    }
}
