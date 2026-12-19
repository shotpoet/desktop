//! 应用资源：图标等随应用嵌入，找不到时回退到 gpui-kit 自带的资源

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

#[derive(rust_embed::RustEmbed)]
#[folder = "assets"]
struct Embedded;

pub struct Assets {
    kit: gpui_kit::assets::Assets,
}

impl Assets {
    pub fn new() -> Self {
        Self { kit: gpui_kit::assets::Assets::new("") }
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some(file) = Embedded::get(path) {
            return Ok(Some(file.data));
        }

        self.kit.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut names: Vec<SharedString> =
            Embedded::iter().filter(|name| name.starts_with(path)).map(|name| name.to_string().into()).collect();
        names.extend(self.kit.list(path)?);

        Ok(names)
    }
}
