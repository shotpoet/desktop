//! 剪辑引擎：把剪辑方案的时间线翻译成 Concat 引擎的片段，负责预览、播放与渲染。
//! Concat 的类型只在这个模块里出现，对外只有时间线、画面字节与文件

mod analysis;
mod curve;
mod effects;
mod error;
mod packs;
mod preview;
mod render;
mod scene;
pub mod studio;
pub mod text;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

pub use analysis::{Preparation, Step, model_sizes};
pub use error::{Error, Result};
pub use packs::{Control, Pack, PackKind, Param, draw_thumbnails, pack, packs, param_value, thumbnails};
pub use preview::{Picture, Preview, silence};
pub use scene::{Scene, Source};

/// 引擎的共用资源：工作目录、字体、已画好的文字图片，抠像与防抖的分析
struct Engine {
    root: PathBuf,
    fonts: Mutex<Option<text::FontBook>>,
    drawn: Mutex<HashMap<u64, scene::Drawn>>,
    analysis: analysis::Analysis,
}

static ROOT: OnceLock<PathBuf> = OnceLock::new();
static ENGINE: LazyLock<std::result::Result<Engine, String>> = LazyLock::new(|| Engine::start().map_err(|error| error.to_string()));

/// 文字图片保留的时间
const KEEP: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// 引擎存放效果包、文字图片与声音缓存的目录，在第一次使用引擎前设置，没有设置时用系统临时目录
pub fn set_dir(dir: PathBuf) {
    let _ = ROOT.set(dir);
}

fn engine() -> Result<&'static Engine> {
    ENGINE.as_ref().map_err(|reason| Error::Effects(reason.clone()))
}

impl Engine {
    fn start() -> Result<Engine> {
        let root = ROOT.get_or_init(|| std::env::temp_dir().join("shotpoet-engine")).clone();
        let texts = root.join("text");

        std::fs::create_dir_all(&texts)?;
        effects::install(&root)?;

        for entry in std::fs::read_dir(&texts)?.flatten() {
            let old = entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|time| time.elapsed().is_ok_and(|age| age > KEEP));

            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }

        let analysis = analysis::Analysis::new(&root);

        Ok(Engine { root, fonts: Mutex::default(), drawn: Mutex::default(), analysis })
    }
}

/// 内容不同时才写，写完再换成正式文件名
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).is_ok_and(|found| found == bytes) {
        return Ok(());
    }

    let part = path.with_extension(format!("part-{}", std::process::id()));

    std::fs::write(&part, bytes)?;

    Ok(std::fs::rename(&part, path)?)
}
