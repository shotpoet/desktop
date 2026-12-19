//! 待移植
#![allow(unused_imports, dead_code)]

use super::{Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, TaskResult, VideoRequest, VideoResult};

impl Channel {
    pub(crate) async fn recraft_image(&self, _ctx: &Ctx, _request: &ImageRequest) -> Result<ImageResult> {
        Err(Error::msg("尚未移植"))
    }}

