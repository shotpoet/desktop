//! 设备标识：首次启动时生成并存入用户数据目录的 `device.json`，云端据此区分各台设备

use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::{
    error::Result,
    fsutil::{read_json, write_json},
};

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<String>,
}

/// 读出本机的设备标识，没有时生成 18 个随机字节的 base64url 并写入
pub async fn id(data_dir: &Path) -> Result<String> {
    let file = data_dir.join("device.json");
    let saved = read_json(&file, Saved::default()).await?;

    if let Some(device) = saved.device.filter(|device| !device.is_empty()) {
        return Ok(device);
    }

    let device = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 18]>());
    tokio::fs::create_dir_all(data_dir).await?;
    write_json(&file, &Saved { device: Some(device.clone()) }).await?;

    Ok(device)
}
