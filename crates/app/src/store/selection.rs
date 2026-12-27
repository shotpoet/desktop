//! 工作台勾选的资产与故事板段落，按勾选顺序随当前项目的下一条消息发出

use gpui_kit::*;
use shotpoet_core::agent::MessageInput;

use super::{AppStore, Board};
use crate::i18n::{t, t_with};

const MAX_MENTIONS: usize = 20;

#[derive(Clone, Default)]
pub struct Selection {
    pub picked: Vec<String>,
    pub scoped: bool,
    pub changed: bool,
    anchor: Option<String>,
}

fn limit_text() -> String {
    t_with("canvasAgent.composer.tooManyMentions", &[("count", MAX_MENTIONS.to_string())])
}

fn exists(board: &Board, key: &str) -> bool {
    match key.split_once(':') {
        Some(("asset", id)) => board.assets.iter().any(|asset| asset.key == id),
        Some(("shot", id)) => board.shots.iter().any(|shot| shot.key == id),
        _ => false,
    }
}

/// 连选范围限于同一集或同类资产，按工作台的显示顺序排列
fn range(board: &Board, key: &str) -> Vec<String> {
    if let Some(id) = key.strip_prefix("asset:")
        && let Some(asset) = board.assets.iter().find(|a| a.key == id)
    {
        return board.assets.iter().filter(|a| a.kind == asset.kind).map(|a| format!("asset:{}", a.key)).collect();
    }
    if let Some(id) = key.strip_prefix("shot:")
        && let Some(shot) = board.shots.iter().find(|s| s.key == id)
    {
        let mut shots: Vec<_> = board.shots.iter().filter(|s| s.episode == shot.episode).collect();
        shots.sort_by_key(|s| s.number);
        return shots.into_iter().map(|s| format!("shot:{}", s.key)).collect();
    }
    vec![]
}

impl Selection {
    pub fn contains(&self, key: &str) -> bool {
        self.picked.iter().any(|item| item == key)
    }

    pub fn remove(&mut self, key: &str) {
        self.picked.retain(|item| item != key);
        self.anchor = None;
    }

    pub fn prune(&mut self, board: &Board) {
        let old = self.picked.len();
        self.picked.retain(|key| exists(board, key));
        if self.picked.len() != old {
            self.changed = true;
            self.anchor = None;
        }
    }

    /// 恢复发送失败或排队的草稿时不丢弃后来选中的对象，合并后在发送前统一检查上限
    pub fn merge(&mut self, other: Self) {
        self.scoped |= other.scoped;
        self.changed |= other.changed;
        for key in other.picked {
            if !self.contains(&key) {
                self.picked.push(key);
            }
        }
    }

    pub fn shots(&self, current: &str) -> Vec<String> {
        if !self.contains(&format!("shot:{current}")) {
            return vec![current.to_owned()];
        }
        self.picked.iter().filter_map(|key| key.strip_prefix("shot:").map(str::to_owned)).collect()
    }

    fn toggle(&mut self, board: &Board, key: &str, shift: bool) -> bool {
        if shift && let Some(anchor) = &self.anchor {
            let list = range(board, key);
            let index = |item: &str| list.iter().position(|value| value == item);
            if let (Some(a), Some(b)) = (index(anchor), index(key)) {
                for item in &list[a.min(b)..=a.max(b)] {
                    if !self.contains(item) {
                        if self.picked.len() >= MAX_MENTIONS {
                            return false;
                        }
                        self.picked.push(item.clone());
                    }
                }
                return true;
            }
        }
        if self.contains(key) {
            self.remove(key);
        } else {
            if self.picked.len() >= MAX_MENTIONS {
                return false;
            }
            self.anchor = Some(key.to_owned());
            self.picked.push(key.to_owned());
        }
        true
    }
}

impl AppStore {
    pub fn toggle_selection(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        if !self.agent_available() || self.project.as_ref() != Some(&board.project.key) || !exists(board, key) {
            return;
        }
        if !self.selection.toggle(board, key, shift) {
            self.chat_toast(limit_text(), false, cx);
        }
        cx.notify();
    }

    pub fn mention_issue(&self, input: &MessageInput) -> Option<String> {
        if input.mentions.len() > MAX_MENTIONS {
            return Some(limit_text());
        }
        let mut scopable = false;
        for mention in &input.mentions {
            if let Some(key) = &mention.asset {
                if !self.board.as_ref().is_some_and(|board| board.assets.iter().any(|asset| asset.key == *key)) {
                    return Some(t("agentSelection.missing"));
                }
                scopable = true;
            }
            if let Some(key) = &mention.shot {
                if !self.board.as_ref().is_some_and(|board| board.shots.iter().any(|shot| shot.key == *key)) {
                    return Some(t("agentSelection.missing"));
                }
                scopable = true;
            }
        }
        (input.scope == "mentions" && !scopable).then(|| t("agentSelection.required"))
    }
}
