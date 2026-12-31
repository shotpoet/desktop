//! 剪辑方案：时间线的数据模型、布局与取值规则，与旧客户端 `ui/src/agent/editor/timeline.ts` 一致，保存的 JSON 可互相读写

pub mod fx;
pub mod grade;
pub mod inspector;
pub mod interaction;
pub mod keyframes;
pub mod layout;
pub mod model;
pub mod ops;
pub mod place;
pub mod subtitles;
pub mod text;
pub mod transcribe;

pub use fx::{
    BLENDS, CURVE_PRESETS, CUTOUT_SUBJECTS, Curve, Cutout, Effect, Fx, MASK_SHAPES, Mask, PACK_BASE, Stabilize, curve_of, edit_fx,
    set_transition_pack, source_elapsed, transition_pack,
};
pub use grade::{FILTER_PRESETS, Grade};
pub use inspector::*;
pub use interaction::*;
pub use keyframes::*;
pub use layout::{
    Layout, Placement, SourceInfo, SourceKind, edge_length, item_length, key_value, layout_timeline, source_span, source_time_at, speed_of,
    transform_at, transition_length, volume_at,
};
pub use model::*;
pub use ops::*;
pub use place::*;
pub use subtitles::*;
pub use text::*;
pub use transcribe::*;
