//! 待移植
#![allow(unused_imports, dead_code)]

use super::{Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, TaskResult, VideoRequest, VideoResult};

impl Channel {
    pub(crate) async fn minimax_image(&self, _ctx: &Ctx, _request: &ImageRequest) -> Result<ImageResult> {
        Err(Error::msg("尚未移植"))
    }    pub(crate) async fn minimax_video(&self, _ctx: &Ctx, _request: &VideoRequest) -> Result<VideoResult> {
        Err(Error::msg("尚未移植"))
    }    pub(crate) async fn minimax_await(&self, _task: &Task) -> Result<(Vec<u8>, String)> {
        Err(Error::msg("尚未移植"))
    }}

