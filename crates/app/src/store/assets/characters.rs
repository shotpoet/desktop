//! 角色库与项目角色共用造型图，导入项目时复制名称和描述

use serde::Deserialize;
use serde_json::json;

use super::*;

#[derive(Deserialize)]
struct Look {
    media: Option<LookMedia>,
}

#[derive(Deserialize)]
struct LookMedia {
    file: Output,
}

#[derive(Deserialize)]
pub struct Character {
    pub key: String,
    pub name: String,
    description: String,
    looks: Vec<Look>,
}

impl Character {
    fn images(&self) -> impl Iterator<Item = &Output> {
        self.looks
            .iter()
            .filter_map(|look| look.media.as_ref().map(|media| &media.file))
            .filter(|file| !file.id.is_empty() && file.kind == "image" && file.deleted_at.is_none())
    }

    pub fn cover(&self) -> Option<&Output> {
        self.images().next()
    }

    pub fn preview(&self) -> Option<String> {
        let file = self.cover()?;
        file.image.as_ref().or(file.file.as_ref()).map(|url| thumb(url, 320))
    }

    pub fn contains(&self, image: &str) -> bool {
        self.images().any(|file| file.id == image)
    }

    pub fn full(&self) -> bool {
        self.looks.len() >= 20
    }
}

#[derive(Default)]
pub struct Characters {
    pub items: Vec<Character>,
    pub loading: bool,
    pub saving: bool,
    pub failed: bool,
    pub count: usize,
    pub scroll: ScrollHandle,
    include_empty: Option<bool>,
    epoch: Option<u64>,
    request: u64,
}

impl Characters {
    pub fn listed(&self) -> impl Iterator<Item = &Character> {
        self.items.iter().filter(|role| self.include_empty == Some(true) || role.cover().is_some())
    }
}

/// 详情窗里选中的角色版本
#[derive(Clone, PartialEq)]
pub struct Picture {
    asset: String,
    version: i64,
    pub image: String,
    pub preview: Option<String>,
}

pub enum Destination {
    New { name: String, description: String },
    Existing(String),
}

impl AppStore {
    pub fn asset_project(&self) -> Option<&str> {
        let key = self.project.as_deref()?;
        (self.agent_available() && self.canvas_board.is_none() && self.board.as_ref()?.project.key == key).then_some(key)
    }

    pub fn character_picture(&self, asset: &Asset, version: &Version) -> Option<Picture> {
        self.asset_project()?;
        if asset.kind != "character" || version.status != "ready" {
            return None;
        }
        let media = self.media(version);
        let file = media.output.as_ref()?;
        if media.missing || file.kind != "image" || file.id.is_empty() {
            return None;
        }
        Some(Picture { asset: asset.key.clone(), version: version.number, image: file.id.clone(), preview: media.image_key(320) })
    }

    pub fn characters_needed(&self) -> bool {
        self.asset_project().is_some() && !self.assets.characters.saving && self.assets.characters.epoch != Some(self.epoch)
    }

    pub fn load_characters(&mut self, cx: &mut Context<Self>) {
        self.request_characters(None, cx);
    }

    pub fn open_characters(&mut self, include_empty: bool, cx: &mut Context<Self>) {
        self.request_characters(Some(include_empty), cx);
    }

    fn request_characters(&mut self, include_empty: Option<bool>, cx: &mut Context<Self>) {
        if self.asset_project().is_none() || self.assets.characters.saving {
            return;
        }
        let epoch = self.epoch;
        let library = &mut self.assets.characters;
        library.include_empty = include_empty;
        library.scroll = ScrollHandle::new();
        library.count = 0;
        if library.epoch == Some(epoch) && library.loading {
            return;
        }
        let request = library.request + 1;
        if library.epoch != Some(epoch) {
            library.items.clear();
        }
        library.request = request;
        library.epoch = Some(epoch);
        library.loading = true;
        library.failed = false;
        let client = self.client.clone();
        cx.notify();
        run(cx, async move { client.get::<Vec<Character>>("/api/characters").await }, move |this, result, cx| {
            if this.assets.characters.request != request {
                return;
            }
            this.assets.characters.loading = false;
            cx.notify();
            if !this.asset_response(epoch, &result, cx) {
                return;
            }
            match result {
                Ok(items) => {
                    this.assets.characters.items = items;
                    this.next_character_page(cx);
                }
                Err(error) => {
                    this.assets.characters.failed = true;
                    this.assets_toast(failure_text(&error, &t("canvasLibrary.loadFailed")), false, cx);
                }
            }
        });
    }

    pub fn next_character_page(&mut self, cx: &mut Context<Self>) {
        let library = &mut self.assets.characters;
        if library.include_empty.is_none() || library.scroll.max_offset().y + library.scroll.offset().y >= px(240.) {
            return;
        }
        let keys: Vec<_> = library.listed().skip(library.count).take(40).map(Character::preview).collect();
        if keys.is_empty() {
            return;
        }
        library.count += keys.len();
        for key in keys.into_iter().flatten() {
            self.load_image(&key, cx);
        }
        cx.notify();
    }

    pub fn import_character(&mut self, key: &str, cx: &mut Context<Self>) {
        let library = &self.assets.characters;
        if library.epoch != Some(self.epoch) || library.loading || library.failed || library.saving {
            return;
        }
        let Some(role) = library.items.iter().find(|role| role.key == key) else { return };
        let Some(cover) = role.cover() else { return };
        let source = MediaSource::Library(cover.id.clone());
        self.create_named_asset("character", Some(source), role.name.clone(), role.description.clone(), cx);
    }

    pub fn save_character_picture(
        &mut self,
        picture: Picture,
        destination: Destination,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Context<Self>) + 'static,
    ) {
        if self.asset_project().is_none()
            || self.assets.characters.saving
            || self.assets.deleting
            || self.assets.adding.contains(&picture.asset)
        {
            return;
        }
        let current = self.asset(&picture.asset).and_then(|asset| {
            let version = asset.versions.iter().find(|v| v.number == picture.version)?;
            self.character_picture(asset, version)
        });
        if current.as_ref().is_none_or(|file| file.image != picture.image) {
            self.assets_toast(t("canvasLibrary.sourceChanged"), false, cx);
            return;
        }
        let library = &mut self.assets.characters;
        let (path, body, success) = match destination {
            Destination::New { name, description } => {
                let (name, description) = (name.trim(), description.trim());
                if name.is_empty() || name.chars().count() > 80 || description.chars().count() > 2000 {
                    return;
                }
                let input =
                    json!({"name": name, "description": description, "looks": [{"name": "", "asset": picture.image}], "voice": null});
                ("/api/characters".to_owned(), input, "canvasLibrary.saved")
            }
            Destination::Existing(key) => {
                if library.epoch != Some(self.epoch) || library.loading || library.failed {
                    return;
                }
                let Some(role) = library.items.iter().find(|role| role.key == key) else { return };
                if role.contains(&picture.image) || role.full() {
                    return;
                }
                (format!("/api/characters/{key}/looks"), json!({"name": "", "asset": picture.image}), "canvasLibrary.lookAdded")
            }
        };
        library.request += 1;
        library.loading = false;
        library.saving = true;
        let client = self.client.clone();
        let epoch = self.epoch;
        cx.notify();
        run(cx, async move { client.post::<_, Character>(&path, &body).await }, move |this, result, cx| {
            this.assets.characters.saving = false;
            cx.notify();
            if !this.asset_response(epoch, &result, cx) {
                return;
            }
            match result {
                Ok(role) => {
                    let items = &mut this.assets.characters.items;
                    if let Some(item) = items.iter_mut().find(|item| item.key == role.key) {
                        *item = role;
                    } else {
                        items.insert(0, role);
                    }
                    this.assets_toast(t(success), true, cx);
                    done(cx);
                }
                Err(error) => {
                    this.assets_toast(failure_text(&error, &t("canvasLibrary.saveFailed")), false, cx);
                    this.load_characters(cx);
                }
            }
        });
    }
}
