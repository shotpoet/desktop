//! 视频字幕擦除与按区域、时段精确擦除

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent::Generation;
use crate::api::{Client, Error};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EraseQuote {
    pub available: bool,
    pub credits_per_minute: i64,
    #[serde(default, deserialize_with = "crate::agent::nullable")]
    pub precise: Vec<Tier>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tier {
    pub edge: u32,
    pub credits_per_minute: i64,
}

#[derive(Clone, Copy, Serialize)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Serialize)]
pub struct Interval {
    pub start: f64,
    pub end: f64,
}

#[derive(Deserialize)]
pub struct Erasure {
    pub generation: Generation,
    pub credits: i64,
}

impl Client {
    pub async fn erase_quote(&self) -> Result<EraseQuote, Error> {
        self.get("/api/subtitle-erasure").await
    }

    pub async fn erase_subtitles(&self, video: &str, boxes: &[Area], precise: bool, ranges: &[Interval]) -> Result<Erasure, Error> {
        let payload = json!({
            "requestId": format!("{:032x}", rand::random::<u128>()),
            "video": video,
            "boxes": boxes,
            "precise": precise,
            "ranges": ranges,
        });
        self.post("/api/subtitle-erasures", &payload).await
    }

    pub async fn erasure_status(&self, key: &str) -> Result<Erasure, Error> {
        self.get(&format!("/api/generations/{key}")).await
    }
}
