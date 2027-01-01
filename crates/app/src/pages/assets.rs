//! 资产库：历史记录按天排列生成结果，个人资产库为收藏与加了标签的资产，我上传的为上传文件；标签对应云端合集，文件夹只存在本机

mod card;
pub mod picker;
mod view;

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use shotpoet_core::api::library::{MediaKind, Output};

use super::cards::ProjectCards;
use crate::chat::time::parse_millis;
use crate::i18n::t;
use crate::store::AppStore;
use crate::store::library::Library;
use crate::store::shelf::Space;
use crate::ui::menu::MenuView;
use crate::ui::popup::CellMap;
use crate::ui::stub::Tint;

/// 固定分类与它们在五种语言里的标签名，任一语言新建的标签都归入同一分类
const CATEGORIES: [(Tint, &str, [&str; 4]); 5] = [
    (Tint::Character, "desktop.assets.character", ["角色", "Characters", "キャラクター", "Personajes"]),
    (Tint::Scene, "desktop.assets.scene", ["场景", "場景", "Scenes", "Escenas"]),
    (Tint::Prop, "desktop.assets.prop", ["道具", "Props", "小道具", "Utilería"]),
    (Tint::Style, "desktop.assets.style", ["风格", "風格", "Styles", "Estilos"]),
    (Tint::Sound, "desktop.assets.sound", ["音效", "Sound effects", "効果音", "Efectos de sonido"]),
];

fn category(name: &str) -> Option<usize> {
    CATEGORIES.iter().position(|(_, key, names)| names.contains(&name) || t(key) == name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    History,
    Personal,
    Uploads,
}

const TABS: [Tab; 3] = [Tab::History, Tab::Personal, Tab::Uploads];

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::History => "desktop.assets.history",
            Self::Personal => "desktop.assets.personal",
            Self::Uploads => "desktop.assets.uploads",
        }
    }

    fn space(self) -> Space {
        if self == Self::Uploads { Space::Uploads } else { Space::Assets }
    }
}

/// 一个可显示的资产
#[derive(Clone)]
struct Asset {
    id: String,
    name: String,
    kind: MediaKind,
    at: i64,
    image: Option<String>,
    file: Option<String>,
    favorite: bool,
    uploaded: bool,
    /// 所在的固定分类与标签
    categories: Vec<usize>,
    tags: Vec<String>,
}

impl Asset {
    fn new(output: &Output, name: &str, kind: MediaKind, created: &str, uploaded: bool) -> Option<Self> {
        if output.deleted_at.is_some() || (!uploaded && output.status != "succeeded") {
            return None;
        }

        Some(Self {
            id: output.id.clone(),
            name: output.display_name().unwrap_or(name).to_owned(),
            kind,
            at: parse_millis(output.created_at.as_deref().unwrap_or(created)).unwrap_or_default(),
            image: output.image.clone(),
            file: output.video.clone().or_else(|| output.file.clone()),
            favorite: output.favorite,
            uploaded,
            categories: Vec::new(),
            tags: Vec::new(),
        })
    }

    fn item(&self) -> String {
        format!("asset:{}", self.id)
    }
}

/// 页签 `tab` 的全部资产，按云端返回的顺序
fn collect(library: &Library, tab: Tab) -> Vec<Asset> {
    let generated = library.generations.iter().flat_map(|generation| {
        generation.outputs.iter().filter_map(|output| Asset::new(output, &generation.title, output.kind, &generation.created_at, false))
    });
    let uploaded = library
        .uploads
        .iter()
        .filter_map(|upload| Asset::new(&upload.output, upload.display_name(), upload.kind, &upload.created_at, true));
    let mut assets: Vec<Asset> = match tab {
        Tab::History => generated.collect(),
        Tab::Uploads => uploaded.collect(),
        Tab::Personal => generated.chain(uploaded).collect(),
    };
    let mut owners: HashMap<&str, Vec<&str>> = HashMap::new();
    for collection in library.collections.iter() {
        for name in &collection.names {
            owners.entry(name).or_default().push(&collection.name);
        }
    }
    for asset in &mut assets {
        for name in owners.get(asset.id.as_str()).into_iter().flatten() {
            match category(name) {
                Some(index) => asset.categories.push(index),
                None => asset.tags.push((*name).to_owned()),
            }
        }
        asset.categories.sort_unstable();
        asset.categories.dedup();
    }
    if tab == Tab::Personal {
        assets.retain(|asset| asset.favorite || !asset.categories.is_empty() || !asset.tags.is_empty());
    }

    assets
}

pub struct AssetLibrary {
    store: Entity<AppStore>,
    cards: Entity<ProjectCards>,
    tab: Tab,
    /// 各页签选中的胶囊
    picks: [usize; 3],
    query: Entity<InputState>,
    folder: Option<String>,
    by_name: bool,
    oldest: bool,
    favorites: bool,
    menu: Option<(String, Entity<MenuView>)>,
    cells: CellMap,
    /// 正在命名的标签：改名时带上合集标识，新建时可带上要加入的资产
    naming: Option<Naming>,
    preview: Option<Asset>,
    scroll: ScrollHandle,
}

struct Naming {
    key: Option<String>,
    asset: Option<String>,
    input: Entity<InputState>,
}

impl AssetLibrary {
    pub fn new(store: Entity<AppStore>, cards: Entity<ProjectCards>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.assets.search")));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        cx.observe(&cards, |_, _, cx| cx.notify()).detach();

        Self {
            store,
            cards,
            tab: Tab::History,
            picks: [0; 3],
            query,
            folder: None,
            by_name: false,
            oldest: false,
            favorites: false,
            menu: None,
            cells: CellMap::default(),
            naming: None,
            preview: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.folder = None;
        self.preview = None;
        self.store.update(cx, |store, cx| store.pull_library(cx));
        cx.notify();
    }

    fn select(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.folder = None;
        self.menu = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn slot(&self) -> usize {
        TABS.iter().position(|tab| *tab == self.tab).unwrap_or_default()
    }

    /// 当前页签的全部资产，未经搜索与胶囊筛选
    fn assets(&self, cx: &App) -> Vec<Asset> {
        collect(&self.store.read(cx).library, self.tab)
    }

    /// 固定分类之外的标签：合集标识与名称
    fn tags(&self, cx: &App) -> Vec<(String, String)> {
        let library = &self.store.read(cx).library;

        library.collections.iter().filter(|item| category(&item.name).is_none()).map(|item| (item.key.clone(), item.name.clone())).collect()
    }

    /// 胶囊 `pick` 是否包含这个资产
    fn matches(&self, pick: usize, asset: &Asset, tags: &[(String, String)]) -> bool {
        match self.tab {
            _ if pick == 0 => true,
            Tab::History | Tab::Uploads => asset.kind == [MediaKind::Image, MediaKind::Video, MediaKind::Audio][pick - 1],
            Tab::Personal if pick <= CATEGORIES.len() => asset.categories.contains(&(pick - 1)),
            Tab::Personal => tags.get(pick - 1 - CATEGORIES.len()).is_some_and(|(_, name)| asset.tags.contains(name)),
        }
    }

    fn visible(&self, assets: &[Asset], tags: &[(String, String)], cx: &App) -> Vec<Asset> {
        let query = self.query.read(cx).value().trim().to_lowercase();
        let shelf = &self.store.read(cx).shelf;
        let pick = self.picks[self.slot()];
        let space = self.tab.space();
        let mut list = assets
            .iter()
            .filter(|asset| {
                let place = shelf.folder_of(space, &asset.item()).map(|folder| &folder.id);

                self.matches(pick, asset, tags)
                    && (!self.favorites || asset.favorite)
                    && (query.is_empty() || asset.name.to_lowercase().contains(&query))
                    && match &self.folder {
                        _ if self.tab == Tab::History => true,
                        Some(folder) => place == Some(folder),
                        None => !query.is_empty() || pick != 0 || place.is_none(),
                    }
            })
            .cloned()
            .collect::<Vec<_>>();
        list.sort_by_key(|asset| std::cmp::Reverse(asset.at));
        if self.oldest {
            list.reverse();
        }
        if self.by_name && self.tab != Tab::History {
            list.sort_by_cached_key(|asset| asset.name.to_lowercase());
        }

        list
    }

    fn name_tag(&mut self, key: Option<String>, name: &str, asset: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let value = name.to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(t("desktop.assets.tagName")));
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_tag(cx);
            }
            cx.notify();
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        self.menu = None;
        self.naming = Some(Naming { key, asset, input });
        cx.notify();
    }

    fn save_tag(&mut self, cx: &mut Context<Self>) {
        let Some(naming) = &self.naming else { return };
        let name = naming.input.read(cx).value().trim().to_owned();
        if name.is_empty() || name.chars().count() > 120 {
            return;
        }
        let Some(naming) = self.naming.take() else { return };
        self.store.update(cx, |store, cx| match naming.key {
            Some(key) => store.rename_tag(key, name, cx),
            None => store.tag_asset(name, naming.asset, false, cx),
        });
        cx.notify();
    }

    fn upload(&mut self, cx: &mut Context<Self>) {
        let request = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        let store = self.store.downgrade();

        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = request.await {
                let _ = store.update(cx, |store, cx| store.upload_assets(paths, cx));
            }
        })
        .detach();
    }

    /// 把原文件保存到选定的位置
    fn save_as(&mut self, asset: &Asset, cx: &mut Context<Self>) {
        let Some(file) = asset.file.clone().or_else(|| asset.image.clone()) else { return };
        let extension = file.split(['?', '#']).next().and_then(|path| path.rsplit('/').next()).and_then(|name| name.rsplit_once('.'));
        let mut name = asset.name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], " ").trim().to_owned();
        if let Some((_, extension)) = extension
            && !name.to_lowercase().ends_with(&format!(".{}", extension.to_lowercase()))
        {
            name = format!("{name}.{extension}");
        }
        let request = cx.prompt_for_new_path(&dirs_download(), Some(&name));
        let client = self.store.read(cx).client.clone();

        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(target))) = request.await else { return };
            let saved = shotpoet_core::spawn(async move {
                let (bytes, _) = client.bytes(&file).await.map_err(|error| error.to_string())?;
                tokio::fs::write(target, bytes).await.map_err(|error| error.to_string())
            })
            .await;
            cx.update(|cx| match saved {
                Ok(Ok(())) => crate::ui::toast::show(cx, t("desktop.assets.saved"), true),
                Ok(Err(reason)) => crate::ui::toast::error(cx, crate::i18n::t_with("desktop.assets.downloadFailed", &[("reason", reason)])),
                Err(_) => {}
            });
        })
        .detach();
    }
}

/// 保存文件时默认打开的目录
fn dirs_download() -> std::path::PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(std::path::PathBuf::from).unwrap_or_default();
    let downloads = home.join("Downloads");

    if downloads.is_dir() { downloads } else { home }
}
