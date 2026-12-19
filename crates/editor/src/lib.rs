//! 剪辑方案：时间线的数据模型、布局与取值规则，与旧客户端 `ui/src/agent/editor/timeline.ts` 一致，保存的 JSON 可互相读写

pub mod layout;
pub mod model;

pub use layout::{Layout, Placement, SourceInfo, SourceKind, edge_length, item_length, key_value, layout_timeline, source_span, source_time_at, speed_of, transform_at, transition_length, volume_at};
pub use model::*;
