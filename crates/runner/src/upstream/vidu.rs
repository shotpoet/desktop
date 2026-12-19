//! 待移植
#![allow(unused_imports, dead_code)]

use super::{Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, TaskResult, VideoRequest, VideoResult};

impl Channel {
    pub(crate) async fn vidu_image(&self, _ctx: &Ctx, _request: &ImageRequest) -> Result<ImageResult> {
        Err(Error::msg("尚未移植"))
    }    pub(crate) async fn vidu_video(&self, _ctx: &Ctx, _request: &VideoRequest) -> Result<VideoResult> {
        Err(Error::msg("尚未移植"))
    }}
pub(crate) fn decode_vidu_task(_body: &[u8]) -> Result<TaskResult> {
    Err(Error::msg("尚未移植"))
}
