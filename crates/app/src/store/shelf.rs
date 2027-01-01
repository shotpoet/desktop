//! 本机整理状态：项目文件夹、回收站与通知已读，按站点、账号与工作区分别存为用户数据目录 `shelf` 下的 JSON

use std::{
    collections::{BTreeSet, HashSet},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;
use crate::chat::time::now_millis;
use crate::pages::projects::Kind;

/// 项目在本机的标识：类型与云端标识
pub fn item_id(kind: Kind, key: &str) -> String {
    format!("{}:{key}", if kind == Kind::Canvas { "canvas" } else { "agent" })
}

/// 文件夹所在的页面
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Space {
    #[default]
    Projects,
    Assets,
    Uploads,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Folder {
    #[serde(default)]
    pub space: Space,
    pub id: String,
    pub name: String,
    pub created_at: i64,
    #[serde(default)]
    pub items: Vec<String>,
}

impl Folder {
    /// 文件夹在回收站里的标识
    pub fn item(&self) -> String {
        format!("folder:{}", self.id)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Recycled {
    pub item: String,
    pub at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Shelf {
    #[serde(skip)]
    path: PathBuf,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub recycled: Vec<Recycled>,
    #[serde(default)]
    pub read: BTreeSet<String>,
}

impl Shelf {
    pub(super) fn open(scope: &str) -> Self {
        let path = shotpoet_core::paths::data_dir().join("shelf").join(format!("{:x}.json", Sha256::digest(scope)));
        let shelf: Self = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();

        Self { path, ..shelf }
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(directory) = self.path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let draft = self.path.with_extension("tmp");
        std::fs::write(&draft, serde_json::to_vec(self)?)?;
        std::fs::rename(draft, &self.path)
    }

    pub fn is_recycled(&self, item: &str) -> bool {
        self.recycled.iter().any(|entry| entry.item == item)
    }

    /// 某个页面的文件夹，不含回收站里的文件夹
    pub fn folders_in(&self, space: Space) -> impl Iterator<Item = &Folder> {
        self.folders.iter().filter(move |folder| folder.space == space && !self.is_recycled(&folder.item()))
    }

    /// 在某个页面所在的文件夹
    pub fn folder_of(&self, space: Space, item: &str) -> Option<&Folder> {
        self.folders_in(space).find(|folder| folder.items.iter().any(|owned| owned == item))
    }
}

impl AppStore {
    fn edit_shelf(&mut self, edit: impl FnOnce(&mut Shelf), cx: &mut Context<Self>) {
        edit(&mut self.shelf);
        if let Err(error) = self.shelf.save() {
            self.toast(t_with("desktop.shelf.saveFailed", &[("reason", error.to_string())]), cx);
        }
        cx.notify();
    }

    /// 新建文件夹，返回标识
    pub fn create_folder(&mut self, space: Space, name: String, cx: &mut Context<Self>) -> String {
        let at = now_millis();
        let id = format!("{at:x}");
        let folder = Folder { space, id: id.clone(), name, created_at: at, items: Vec::new() };
        self.edit_shelf(|shelf| shelf.folders.insert(0, folder), cx);

        id
    }

    pub fn rename_folder(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        self.edit_shelf(
            |shelf| {
                if let Some(folder) = shelf.folders.iter_mut().find(|folder| folder.id == id) {
                    folder.name = name;
                }
            },
            cx,
        );
    }

    /// 删除文件夹，里面的项目不受影响
    pub fn remove_folder(&mut self, id: &str, cx: &mut Context<Self>) {
        self.edit_shelf(
            |shelf| {
                shelf.recycled.retain(|entry| entry.item != format!("folder:{id}"));
                shelf.folders.retain(|folder| folder.id != id);
            },
            cx,
        );
    }

    /// 移到 `space` 的文件夹，`folder` 为空时移出
    pub fn file_items(&mut self, space: Space, items: &[String], folder: Option<&str>, cx: &mut Context<Self>) {
        self.edit_shelf(
            |shelf| {
                for entry in shelf.folders.iter_mut().filter(|entry| entry.space == space) {
                    entry.items.retain(|item| !items.contains(item));
                    if Some(entry.id.as_str()) == folder {
                        entry.items.extend(items.iter().cloned());
                    }
                }
            },
            cx,
        );
    }

    pub fn recycle(&mut self, items: &[String], cx: &mut Context<Self>) {
        let at = now_millis();
        self.edit_shelf(
            |shelf| {
                shelf.recycled.retain(|entry| !items.contains(&entry.item));
                shelf.recycled.splice(0..0, items.iter().map(|item| Recycled { item: item.clone(), at }));
            },
            cx,
        );
    }

    /// 移出回收站，恢复到原来的位置
    pub fn restore_items(&mut self, items: &[String], cx: &mut Context<Self>) {
        self.edit_shelf(|shelf| shelf.recycled.retain(|entry| !items.contains(&entry.item)), cx);
    }

    /// 云端项目删除后清理本机记录
    pub fn forget_item(&mut self, item: &str, cx: &mut Context<Self>) {
        self.edit_shelf(
            |shelf| {
                shelf.recycled.retain(|entry| entry.item != item);
                for folder in &mut shelf.folders {
                    folder.items.retain(|owned| owned != item);
                }
            },
            cx,
        );
    }

    pub fn mark_read(&mut self, ids: impl IntoIterator<Item = String>, cx: &mut Context<Self>) {
        let ids: HashSet<String> = ids.into_iter().filter(|id| !self.shelf.read.contains(id)).collect();
        if !ids.is_empty() {
            self.edit_shelf(|shelf| shelf.read.extend(ids), cx);
        }
    }
}
