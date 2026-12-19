//! 平台 Agent 接口：工作台（`workbench`）、对话与消息（`message`）等，按接口分组放在各子模块里，
//! 原有的 `shotpoet_core::agent::{Project, Session, Message, Workspace, ...}` 路径保持可用

use serde::{Deserialize, Deserializer};

mod asset;
mod card;
mod edit;
mod export;
mod message;
mod misc;
mod plan;
mod script;
mod shot;
mod workbench;

pub use asset::*;
pub use card::*;
pub use edit::*;
pub use export::*;
pub use message::*;
pub use misc::*;
pub use plan::*;
pub use script::*;
pub use shot::*;
pub use workbench::*;

/// 接口里的空列表可能序列化为 `null`
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}
