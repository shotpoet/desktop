//! 外框的版面状态：侧栏是否收起、对话栏宽度与窗口位置，存于用户数据目录的 `layout.json`；
//! 以全局状态提供，侧栏、标题栏的开关与对话栏的拖宽都读写它

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::*;
use serde::{Deserialize, Serialize};

/// 对话栏宽度：320 到 560，默认 400
pub const CHAT_MIN_WIDTH: f32 = 320.;
pub const CHAT_MAX_WIDTH: f32 = 560.;
pub const CHAT_DEFAULT_WIDTH: f32 = 400.;

/// 侧栏宽度：`w-62`
pub const SIDEBAR_WIDTH: f32 = 248.;

/// 展开与收起的过渡时长：`duration-250`
pub const SIDEBAR_MS: u64 = 250;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    sidebar_collapsed: bool,
    #[serde(default = "default_chat_width")]
    chat_width: f32,
    #[serde(default)]
    window: Option<WindowRect>,
}

fn default_chat_width() -> f32 {
    CHAT_DEFAULT_WIDTH
}

fn file() -> Option<PathBuf> {
    // 调试时用环境变量指定存放位置，不改动真实的版面设置
    if let Some(path) = std::env::var_os("SHOTPOET_LAYOUT") {
        return Some(PathBuf::from(path));
    }

    Some(directories::ProjectDirs::from("ai", "shotpoet", "ShotPoet")?.data_dir().join("layout.json"))
}

fn read() -> Saved {
    file().and_then(|path| std::fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or(Saved {
        sidebar_collapsed: false,
        chat_width: CHAT_DEFAULT_WIDTH,
        window: None,
    })
}

/// 版面状态
#[derive(Clone)]
pub struct Layout {
    pub sidebar_collapsed: bool,
    /// 侧栏开合的次数：过渡动画以它区分每一次开合，首次渲染不播放
    pub toggles: u32,
    pub chat_width: f32,
    pub window: Option<WindowRect>,
}

impl Global for Layout {}

impl Layout {
    pub fn load() -> Self {
        let saved = read();
        let width = saved.chat_width;

        Self {
            sidebar_collapsed: saved.sidebar_collapsed,
            toggles: 0,
            chat_width: if (CHAT_MIN_WIDTH..=CHAT_MAX_WIDTH).contains(&width) { width.round() } else { CHAT_DEFAULT_WIDTH },
            window: saved.window,
        }
    }

    fn save(&self) {
        let Some(path) = file() else { return };
        let saved = Saved { sidebar_collapsed: self.sidebar_collapsed, chat_width: self.chat_width, window: self.window };

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(&saved) {
            let _ = std::fs::write(path, bytes);
        }
    }

    pub fn get(cx: &App) -> Self {
        cx.try_global::<Layout>().cloned().unwrap_or_else(Layout::load)
    }

    /// 收起或展开侧栏
    pub fn toggle_sidebar(cx: &mut App) {
        let mut layout = Self::get(cx);
        layout.sidebar_collapsed = !layout.sidebar_collapsed;
        layout.toggles += 1;
        layout.save();
        crate::ui::toast::set_inset(cx, if layout.sidebar_collapsed { 0. } else { SIDEBAR_WIDTH });
        cx.set_global(layout);
        cx.refresh_windows();
    }

    /// 拖动结束后写入对话栏宽度
    pub fn set_chat_width(width: f32, cx: &mut App) {
        let mut layout = Self::get(cx);
        layout.chat_width = clamp_chat(width);
        layout.save();
        cx.set_global(layout);
        cx.refresh_windows();
    }

    /// 记下窗口位置与大小
    pub fn set_window(rect: WindowRect, cx: &mut App) {
        let mut layout = Self::get(cx);
        if layout.window == Some(rect) {
            return;
        }
        layout.window = Some(rect);
        layout.save();
        cx.set_global(layout);
    }
}

pub fn clamp_chat(width: f32) -> f32 {
    width.clamp(CHAT_MIN_WIDTH, CHAT_MAX_WIDTH).round()
}

/// 弹簧曲线：`--ease-spring`，33 个采样点的分段线性插值
pub fn spring(t: f32) -> f32 {
    const POINTS: [f32; 33] = [
        0.0, 0.0275, 0.0969, 0.1913, 0.2981, 0.4079, 0.5141, 0.6123, 0.6998, 0.7756, 0.8392, 0.8914, 0.9328, 0.9648, 0.9886, 1.0055,
        1.0169, 1.0238, 1.0274, 1.0284, 1.0276, 1.0256, 1.023, 1.0199, 1.0168, 1.0138, 1.011, 1.0085, 1.0064, 1.0046, 1.0031, 1.0019, 1.0,
    ];

    let t = t.clamp(0., 1.);
    let scaled = t * 32.;
    let index = (scaled.floor() as usize).min(31);
    let fraction = scaled - index as f32;

    POINTS[index] + (POINTS[index + 1] - POINTS[index]) * fraction
}

pub fn sidebar_duration() -> Duration {
    Duration::from_millis(SIDEBAR_MS)
}
