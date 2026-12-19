//! 引用与附件显示用的信息：名称与缩略图，以及输入框里可以引用的项目对象

use shotpoet_core::agent::Mention;

use crate::{
    i18n::{t, t_with},
    store::AppStore,
};

/// 引用与附件显示用的信息：名称、图片的站内路径（视频为封面）与没有图时的图标
#[derive(Clone, Debug)]
pub struct Visual {
    pub name: String,
    pub image: Option<String>,
    pub video: bool,
    pub icon: &'static str,
}

impl Visual {
    fn icon(name: String, icon: &'static str) -> Self {
        Self { name, image: None, video: false, icon }
    }
}

/// 引用的标识与接口的 `Mention` 互转：`asset:<标识>`、`shot:<标识>`、`export:<标识>`、`file:<资源库文件名>`
pub fn mention_key(mention: &Mention) -> String {
    if let Some(asset) = &mention.asset {
        format!("asset:{asset}")
    } else if let Some(shot) = &mention.shot {
        format!("shot:{shot}")
    } else if let Some(export) = &mention.export {
        format!("export:{export}")
    } else if let Some(node) = &mention.node {
        format!("node:{node}")
    } else {
        format!("file:{}", mention.file.clone().unwrap_or_default())
    }
}

pub fn to_mention(key: &str) -> Mention {
    let (kind, value) = key.split_once(':').unwrap_or(("file", key));
    let value = Some(value.to_owned());

    match kind {
        "asset" => Mention { asset: value, ..Mention::default() },
        "shot" => Mention { shot: value, ..Mention::default() },
        "export" => Mention { export: value, ..Mention::default() },
        "node" => Mention { node: value, ..Mention::default() },
        _ => Mention { file: value, ..Mention::default() },
    }
}

fn pad(value: i64) -> String {
    format!("{value:02}")
}

/// 段落的引用名：`EP01 · SEG 01`
pub fn shot_name(store: &AppStore, shot: &shotpoet_core::agent::Shot) -> String {
    let episode = store
        .board
        .as_ref()
        .and_then(|board| board.episodes.iter().find(|episode| episode.key == shot.episode))
        .map_or(0, |episode| episode.number);

    t_with("agent.composer.segment", &[("episode", pad(episode)), ("number", pad(shot.number))])
}

/// 引用的名称与缩略图：项目对象取工作台，资源库文件取刚发出时的本机预览、资源库与工作台的上传文件，音频显示 `music` 图标
pub fn visual(store: &AppStore, key: &str) -> Visual {
    let Some(board) = store.board.as_ref() else { return Visual::icon(t("agent.chat.missing"), "type-image") };
    let (kind, value) = key.split_once(':').unwrap_or(("file", key));

    match kind {
        "asset" => match board.assets.iter().find(|asset| asset.key == value) {
            Some(asset) => Visual {
                name: asset.name.clone(),
                image: board.asset_image(asset).map(str::to_owned),
                video: false,
                icon: asset_icon(&asset.kind),
            },
            None => Visual::icon(t("agent.chat.missing"), "type-image"),
        },
        "shot" => match board.shots.iter().find(|shot| shot.key == value) {
            Some(shot) => Visual {
                name: shot_name(store, shot),
                image: board.shot_image(shot).map(str::to_owned),
                video: shot.media.iter().any(|media| media.kind == "video" && media.adopted),
                icon: "agent-storyboard",
            },
            None => Visual::icon(t("agent.chat.missing"), "type-image"),
        },
        "export" => match board.exports.iter().find(|item| item.key == value) {
            Some(item) => {
                let episode = board.episodes.iter().find(|episode| episode.key == item.episode).map_or(0, |episode| episode.number);

                Visual::icon(t_with("agent.composer.film", &[("episode", pad(episode)), ("number", item.number.to_string())]), "type-video")
            }
            None => Visual::icon(t("agent.chat.missing"), "type-image"),
        },
        "file" => {
            let upload = board
                .uploads
                .iter()
                .map(|upload| (&upload.output.id, upload.output.image.clone(), upload.output.kind.clone(), String::new()))
                .find(|(id, ..)| id.as_str() == value);
            let library = store.chat.library.iter().find(|upload| upload.output.id == value);

            if let Some(upload) = library {
                let audio = matches!(upload.output.kind, shotpoet_core::api::library::MediaKind::Audio);
                let video = matches!(upload.output.kind, shotpoet_core::api::library::MediaKind::Video);
                let name = if upload.output.title.is_empty() { upload.title.clone() } else { upload.output.title.clone() };
                let name = if name.is_empty() { value.to_owned() } else { name };

                return Visual {
                    name,
                    image: if audio { None } else { upload.output.image.clone().or_else(|| upload.output.file.clone()) },
                    video,
                    icon: if audio {
                        "music"
                    } else if video {
                        "type-video"
                    } else {
                        "type-image"
                    },
                };
            }

            match upload {
                Some((id, image, kind, _)) => {
                    Visual { name: id.clone(), image, video: kind == "video", icon: if kind == "audio" { "music" } else { "type-image" } }
                }
                None => Visual::icon(value.to_owned(), "type-image"),
            }
        }
        _ => Visual::icon(t("agent.chat.missing"), "type-image"),
    }
}

pub fn asset_icon(kind: &str) -> &'static str {
    match kind {
        "character" => "profile",
        "scene" => "media-image",
        _ => "category-all",
    }
}

/// 输入框里可以引用的项目对象：资产、段落（按集号与序号排）与已完成的成片
#[derive(Clone, Debug)]
pub struct ProjectMention {
    pub mention: String,
    pub name: String,
    pub image: Option<String>,
    pub video: bool,
    pub icon: &'static str,
    pub group: &'static str,
}

pub fn project_mentions(store: &AppStore) -> Vec<ProjectMention> {
    let Some(board) = store.board.as_ref() else { return Vec::new() };
    let mut items: Vec<ProjectMention> = board
        .assets
        .iter()
        .map(|asset| ProjectMention {
            mention: format!("asset:{}", asset.key),
            name: asset.name.clone(),
            image: board.asset_image(asset).map(str::to_owned),
            video: false,
            icon: asset_icon(&asset.kind),
            group: "asset",
        })
        .collect();

    let number = |episode: &str| board.episodes.iter().find(|item| item.key == episode).map_or(0, |item| item.number);
    let mut shots: Vec<&shotpoet_core::agent::Shot> = board.shots.iter().collect();
    shots.sort_by_key(|shot| (number(&shot.episode), shot.number));

    items.extend(shots.into_iter().map(|shot| ProjectMention {
        mention: format!("shot:{}", shot.key),
        name: shot_name(store, shot),
        image: board.shot_image(shot).map(str::to_owned),
        video: shot.media.iter().any(|media| media.kind == "video" && media.adopted),
        icon: "agent-storyboard",
        group: "shot",
    }));

    items.extend(board.exports.iter().filter(|item| item.status == "done").map(|item| ProjectMention {
        mention: format!("export:{}", item.key),
        name: t_with("agent.composer.film", &[("episode", pad(number(&item.episode))), ("number", item.number.to_string())]),
        image: None,
        video: true,
        icon: "type-video",
        group: "film",
    }));

    items
}
