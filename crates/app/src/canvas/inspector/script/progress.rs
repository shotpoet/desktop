//! 分镜脚本的制作进度：确认到第几步，以及角色、场景与分镜各自生成的节点。只保存在本机

use std::cell::OnceCell;
use std::path::PathBuf;

use super::*;
use crate::canvas::layout::{media, output, preview};

/// 分镜的视频节点在记录里的后缀，没有后缀的是图片节点
const CLIP: &str = "#video";

#[derive(Default)]
pub(in crate::canvas) struct Progress(OnceCell<Value>);

fn file() -> PathBuf {
    shotpoet_core::paths::data_dir().join("canvas-storyboards.json")
}

pub(in crate::canvas) fn clip_part(shot: &str) -> String {
    format!("{shot}{CLIP}")
}

impl Progress {
    fn all(&self) -> &Value {
        self.0.get_or_init(|| {
            let saved = std::fs::read(file()).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok());
            saved.filter(Value::is_object).unwrap_or_else(|| json!({}))
        })
    }

    fn change(&mut self, node: &str, apply: impl FnOnce(&mut Value)) {
        let mut all = self.all().clone();
        if !all[node].is_object() {
            all[node] = json!({"step":0,"made":{}});
        }
        apply(&mut all[node]);
        let file = file();
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(file, all.to_string());
        self.0 = OnceCell::from(all);
    }

    /// 已确认的步数
    fn step(&self, node: &str) -> usize {
        self.all()[node]["step"].as_u64().unwrap_or(0) as usize
    }

    pub(super) fn confirm(&mut self, node: &str, step: usize) {
        if self.step(node) < step {
            self.change(node, |entry| entry["step"] = json!(step));
        }
    }

    fn made(&self, node: &str, part: &str) -> Option<&str> {
        self.all()[node]["made"][part].as_str()
    }

    pub(in crate::canvas) fn record(&mut self, node: &str, parts: &[(String, String)]) {
        self.change(node, |entry| {
            for (part, made) in parts {
                entry["made"][part] = json!(made);
            }
        });
    }
}

impl Inspector {
    pub(in crate::canvas) fn record_part(&mut self, script: &str, part: String, node: String) {
        self.progress.record(script, &[(part, node)]);
    }

    /// 上传的文件在画布上已有节点时，记录改为指向那个节点
    pub(in crate::canvas) fn follow_part(&mut self, from: &str, to: &str) {
        let found = self.progress.all().as_object().into_iter().flatten().find_map(|(script, entry)| {
            let made = entry["made"].as_object()?;
            made.iter().find(|(_, node)| *node == from).map(|(part, _)| (script.clone(), part.clone()))
        });
        if let Some((script, part)) = found {
            self.record_part(&script, part, to.to_owned());
        }
    }
}

/// 角色、场景与分镜的画面
pub(in crate::canvas) enum Picture {
    Missing,
    Draft(String),
    Pending(String),
    Failed(String),
    Ready(String, String),
}

impl Picture {
    pub(in crate::canvas) fn path(&self) -> Option<&str> {
        if let Self::Ready(_, path) = self { Some(path) } else { None }
    }

    pub(super) fn node(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Draft(id) | Self::Pending(id) | Self::Failed(id) | Self::Ready(id, _) => Some(id),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::canvas) enum Stage {
    Done,
    Current,
    Todo,
    /// 已经走过这一步，但还有资产没有设定图
    Missing,
}

/// 三个步骤的状态与各自完成的比例
#[derive(Clone, Copy)]
pub(in crate::canvas) struct Track {
    pub(in crate::canvas) stages: [Stage; 3],
    pub(super) ratios: [f32; 3],
}

fn ratio(done: usize, total: usize) -> f32 {
    if total == 0 { 1. } else { done as f32 / total as f32 }
}

/// 分镜图与运动提示词都已写好
pub(super) fn prompted(shot: &Value) -> bool {
    !string(&shot["image"]).trim().is_empty() && !string(&shot["video"]).trim().is_empty()
}

pub(super) fn elements(doc: &Value) -> impl Iterator<Item = &Value> {
    array(&doc[PEOPLE]).iter().chain(array(&doc[SCENES]))
}

/// 分镜里出场的角色与场景
pub(super) fn cast(doc: &Value, shot: &Value) -> Vec<Value> {
    let listed = array(&shot[PEOPLE]).iter().map(string).chain([string(&shot["scene"])]);
    listed.filter_map(|part| elements(doc).find(|element| id(element) == part)).cloned().collect()
}

impl Canvas {
    fn picture_of(&self, node: &Value) -> Picture {
        let made = key(node).to_owned();
        if node["kind"] == "draft" {
            return Picture::Draft(made);
        }
        if output(node)["status"] == "failed" {
            return Picture::Failed(made);
        }
        match preview(node) {
            Some(path) => Picture::Ready(made, path.to_owned()),
            None => Picture::Pending(made),
        }
    }

    /// 角色或场景的设定图：先取本机记录的节点，没有记录时取画布上同名的图片
    pub(in crate::canvas) fn element_picture(&self, script: &str, element: &Value) -> Picture {
        let made = self.inspector.progress.made(script, id(element));
        if let Some(made) = made.filter(|made| self.imports.holding(made)) {
            return Picture::Pending(made.to_owned());
        }
        let recorded = made.and_then(|made| self.node(made));
        let name = string(&element["name"]).trim();
        let named = || {
            let same = |node: &&Value| media(node) == "image" && !node["script"].is_object() && string(&node["name"]).trim() == name;
            (!name.is_empty()).then(|| self.nodes.iter().filter(same).max_by_key(|node| preview(node).is_some())).flatten()
        };
        recorded.or_else(named).map_or(Picture::Missing, |node| self.picture_of(node))
    }

    /// 分镜已建立的图片或视频节点
    pub(super) fn shot_picture(&self, script: &str, shot: &str, clip: bool) -> Picture {
        let part = if clip { clip_part(shot) } else { shot.to_owned() };
        let node = self.inspector.progress.made(script, &part).and_then(|made| self.node(made));
        node.map_or(Picture::Missing, |node| self.picture_of(node))
    }

    /// `at` 为弹窗正在显示的步骤，卡面上取第一个没有完成的步骤
    pub(in crate::canvas) fn story_track(&self, script: &str, doc: &Value, at: Option<usize>) -> Track {
        let confirmed = self.inspector.progress.step(script);
        let total = elements(doc).count();
        let drawn = elements(doc).filter(|element| self.element_picture(script, element).path().is_some()).count();
        let shots = array(&doc[SHOTS]);
        let written = shots.iter().filter(|shot| prompted(shot)).count();
        let complete =
            [confirmed > 0 || drawn > 0, drawn == total && (total > 0 || confirmed > 1), confirmed > 2 && written == shots.len()];
        let current = at.or_else(|| complete.iter().position(|done| !done));
        let stages = std::array::from_fn(|index| {
            if Some(index) == current {
                Stage::Current
            } else if complete[index] {
                Stage::Done
            } else if index == 1 && (confirmed > 1 || current == Some(2)) {
                Stage::Missing
            } else {
                Stage::Todo
            }
        });
        Track { stages, ratios: [1., ratio(drawn, total), ratio(written, shots.len())] }
    }
}
