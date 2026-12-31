//! 完整剪辑工作区，界面和合成引擎共用效果包

use std::path::Path;

pub use concat::embedded::{
    Action, Button, Color, Cursor, Editor, Event, Frame, HostBar, HostColors, InputMethod, Key, Point, WindowButtons, worker,
};

pub use concat_host::projects::folder_name as file_name;

mod project;
mod publish;
mod sources;
pub use project::{Media, Project, describe, has_document};
pub use publish::Publication;
pub use sources::bin;

pub fn start(root: &Path) -> Result<Editor, String> {
    crate::engine().map_err(|error| error.to_string())?;
    crate::effects::write_packages(root).map_err(|error| error.to_string())?;
    Editor::new(root, sources::template)
}
