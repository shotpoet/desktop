//! 每个账号、工作区和剪辑方案独立保存原生工程

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use shotpoet_editor::{Layout, Timeline, empty_timeline};
use shotpoet_engine::studio::{Media, Project};
use shotpoet_exporter::{CancellationToken, Resolution, frame_size};

use crate::editors;
use crate::i18n::t;
use crate::store::{AppStore, EditFormat, Materials, default_resolution};

pub(super) struct Source {
    pub folder: PathBuf,
    pub name: String,
    pub cut: Option<String>,
    timeline: Timeline,
    format: EditFormat,
    fps: u32,
    create: bool,
    materials: Option<Materials>,
    names: std::collections::HashMap<String, String>,
}

pub(super) fn local_root(store: &AppStore) -> PathBuf {
    let scope = Sha256::digest(store.storage_scope());
    shotpoet_core::paths::data_dir().join("studio/local").join(format!("{scope:x}"))
}

impl Source {
    pub fn local(store: &AppStore) -> Self {
        Self {
            folder: local_root(store),
            name: t("studio.projects"),
            cut: None,
            timeline: empty_timeline(),
            format: EditFormat { ratio: 16. / 9., ratio_label: "16:9".into(), resolution: "1080p".into() },
            fps: 30,
            create: false,
            materials: None,
            names: Default::default(),
        }
    }

    pub fn configure(&mut self, draft: &super::form::Draft) {
        self.create = true;
        self.name.clone_from(&draft.name);
        self.fps = draft.fps;
        self.format = draft.format();
        self.timeline.ratio = Some(self.format.ratio_label.clone());
    }

    pub fn of(store: &AppStore) -> Option<Self> {
        let board = store.board.as_ref()?;
        let edit = store.current_edit()?;
        let format = store.cut_format(board, &edit.episode, &edit.timeline);
        let cut = store.open_cut_id()?;
        let key = serde_json::to_vec(&(store.storage_scope(), &store.project, &store.canvas_board, &edit.episode, &cut)).ok()?;
        let folder = shotpoet_core::paths::data_dir().join("studio/projects").join(format!("{:x}", Sha256::digest(key)));
        let names = edit
            .timeline
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| item.has_source())
            .map(|item| (item.key.clone(), store.clip_name(item)))
            .collect();
        Some(Self {
            folder,
            name: edit.name,
            cut: Some(cut),
            timeline: edit.timeline,
            format,
            fps: 30,
            create: true,
            names,
            materials: Some(store.materials()?),
        })
    }

    pub async fn prepare(self, folder: PathBuf, cancel: CancellationToken, progress: editors::Progress) -> Result<PathBuf> {
        let root = self.folder;
        anyhow::ensure!(folder.parent() == Some(root.as_path()), "{}", t("studio.closed"));
        if !self.create || folder.try_exists()? {
            anyhow::ensure!(
                !folder.is_symlink() && folder.join("concat.json").is_file() && shotpoet_engine::studio::has_document(&folder),
                "{}",
                t("studio.incomplete")
            );
            return Ok(folder);
        }
        let project = if self.timeline.tracks.iter().any(|track| !track.items.is_empty()) {
            let materials = self.materials.context("Missing project media")?;
            Some(
                editors::Project::prepare(self.name.clone(), self.timeline.clone(), false, self.format.clone(), materials, &progress)
                    .await?,
            )
        } else {
            None
        };
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&root)?;
            let staging = tempfile::tempdir_in(&root)?;
            let mut media = Vec::new();
            let mut indices = std::collections::HashMap::new();
            let layout = Layout::default();
            let resolution = Resolution::parse(default_resolution(&self.format.resolution)).unwrap_or(Resolution::P1080);
            let mut size = frame_size(self.format.ratio, resolution);
            if let Some(project) = &project {
                size = project.size;
                let mut titles = vec![None; project.media.len()];
                for item in project.timeline.tracks.iter().flat_map(|track| &track.items) {
                    if let Some(index) = project.index(item) {
                        indices.insert(item.key.clone(), index);
                        titles[index] = self.names.get(&item.key);
                    }
                }
                for (n, file) in project.media.iter().enumerate() {
                    let name = match titles[n] {
                        Some(name) => media_name(name, &file.path, "ShotPoet"),
                        None => file.name(n),
                    };
                    let dir = PathBuf::from("Media").join(format!("{:03}", n + 1));
                    copy_media(&staging.path().join(&dir), &file.path, &name, &cancel)?;
                    media.push(Media { path: dir.join(name), source: file.source.clone() });
                }
            }
            Project {
                name: &self.name,
                size,
                fps: self.fps,
                timeline: project.as_ref().map_or(&self.timeline, |p| &p.timeline),
                layout: project.as_ref().map_or(&layout, |p| &p.layout),
                media: &media,
                indices,
            }
            .create(staging.path(), &folder)
            .map_err(anyhow::Error::msg)?;
            anyhow::ensure!(!cancel.is_cancelled(), "{}", t("studio.closed"));
            let staged = staging.path().join("Project");
            if !media.is_empty() {
                std::fs::rename(staging.path().join("Media"), staged.join("Media"))?;
            }
            if !folder.join("concat.json").is_file() {
                std::fs::rename(staged, &folder)?;
            }
            Ok(folder)
        })
        .await?
    }
}

pub(super) fn media_name(title: &str, path: &Path, default: &str) -> String {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && s.len() <= 10 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    let name: String = title.chars().filter(|c| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c)).take(46).collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = name.rsplit_once('.').filter(|(_, suffix)| suffix.eq_ignore_ascii_case(ext)).map_or(name, |(stem, _)| stem);
    let safe = shotpoet_engine::studio::file_name(if stem.is_empty() { default } else { stem });
    let name = format!("{safe}.{ext}");
    if name.eq_ignore_ascii_case("source.json") { format!("_{name}") } else { name }
}

pub(super) fn copy_media(folder: &Path, file: &Path, name: &str, cancel: &CancellationToken) -> Result<()> {
    use std::io::{Read, Write};
    std::fs::create_dir_all(folder)?;
    let mut source = std::fs::File::open(file).context(t("editors.missingMedia"))?;
    let mut output = tempfile::NamedTempFile::new_in(folder)?;
    let mut buf = vec![0; 1024 * 1024];
    loop {
        anyhow::ensure!(!cancel.is_cancelled(), "{}", t("studio.closed"));
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
    }
    output.as_file_mut().sync_all()?;
    let path = folder.join(name);
    output.persist_noclobber(&path)?;
    Ok(())
}

pub(super) fn current(root: &Path) -> PathBuf {
    if let Ok(name) = std::fs::read_to_string(root.join("active"))
        && Path::new(&name).file_name() == Some(name.as_ref())
    {
        let chosen = root.join(&name);
        if !chosen.is_symlink() && chosen.join("concat.json").is_file() {
            return chosen;
        }
    }
    root.join("Project")
}

pub(super) fn remember(path: &Path) -> Result<()> {
    use std::io::Write;
    let root = path.parent().context("Missing project directory")?;
    let name = path.file_name().and_then(|s| s.to_str()).context("Invalid project name")?;
    let mut state = tempfile::NamedTempFile::new_in(root)?;
    state.write_all(name.as_bytes())?;
    state.persist(root.join("active"))?;
    Ok(())
}
