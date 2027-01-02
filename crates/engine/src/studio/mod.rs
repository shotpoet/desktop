//! 完整剪辑工作区，界面和合成引擎共用效果包

use std::path::Path;

pub use concat::embedded::{
    Action, Button, Color, Cursor, Editor, Event, Frame, HostBar, HostColors, InputMethod, Key, Point, WindowButtons, Words, set_library,
    set_words, worker,
};

pub use concat_host::projects::{folder_name as file_name, rename as rename_project};

mod project;
mod publish;
mod sources;
pub use project::{Media, Project, ProjectInfo, ProjectPreview, can_open, describe, has_document, preview};
pub use publish::Publication;
pub use sources::bin;

pub fn start(root: &Path) -> Result<Editor, String> {
    crate::engine().map_err(|error| error.to_string())?;
    crate::effects::write_packages(root).map_err(|error| error.to_string())?;
    Editor::new(root, sources::template)
}
