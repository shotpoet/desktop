//! 外框的版面状态：侧栏是否展开、对话栏宽度与窗口位置，存于用户数据目录的 `layout.json`；
//! 以全局状态提供，侧栏、标题栏的开关与对话栏的拖宽都读写它

use std::path::PathBuf;

use gpui_kit::*;
use serde::{Deserialize, Serialize};

/// 对话栏宽度：320 到 560，默认 400
pub const CHAT_MIN_WIDTH: f32 = 320.;
pub const CHAT_MAX_WIDTH: f32 = 560.;
pub const CHAT_DEFAULT_WIDTH: f32 = 400.;
pub const CUT_DEFAULT_HEIGHT: f32 = 340.;
pub const CUT_MIN_HEIGHT: f32 = 240.;
pub const CUT_MAX_HEIGHT: f32 = 900.;

/// 悬浮侧栏与窗口边缘的距离
pub const SIDEBAR_GAP: f32 = 8.;
/// 侧栏收起时只显示图标，展开时显示名称与项目列表
pub const SIDEBAR_RAIL: f32 = 64.;
pub const SIDEBAR_PANEL: f32 = 240.;

/// 展开与收起的过渡时长
pub const SIDEBAR_MS: u64 = 280;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct WindowRect {
    #[serde(default)]
    pub display: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    sidebar_expanded: bool,
    #[serde(default = "default_chat_width")]
    chat_width: f32,
    #[serde(default)]
    cut_height: Option<f32>,
    #[serde(default)]
    window: Option<WindowRect>,
}

fn default_chat_width() -> f32 {
    CHAT_DEFAULT_WIDTH
}

fn file() -> PathBuf {
    std::env::var_os("SHOTPOET_LAYOUT").map(PathBuf::from).unwrap_or_else(|| shotpoet_core::paths::data_dir().join("layout.json"))
}

fn read() -> Saved {
    std::fs::read(file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or(Saved {
        sidebar_expanded: false,
        chat_width: CHAT_DEFAULT_WIDTH,
        cut_height: None,
        window: None,
    })
}

/// 版面状态
#[derive(Clone)]
pub struct Layout {
    pub sidebar_expanded: bool,
    pub chat_width: f32,
    pub cut_height: f32,
    pub window: Option<WindowRect>,
}

impl Global for Layout {}

impl Layout {
    pub fn load() -> Self {
        let saved = read();
        let width = saved.chat_width;

        Self {
            sidebar_expanded: saved.sidebar_expanded,
            chat_width: if (CHAT_MIN_WIDTH..=CHAT_MAX_WIDTH).contains(&width) { width.round() } else { CHAT_DEFAULT_WIDTH },
            cut_height: saved.cut_height.filter(|h| (CUT_MIN_HEIGHT..=CUT_MAX_HEIGHT).contains(h)).unwrap_or(CUT_DEFAULT_HEIGHT),
            window: saved.window,
        }
    }

    fn save(&self) {
        let path = file();
        let saved = Saved {
            sidebar_expanded: self.sidebar_expanded,
            chat_width: self.chat_width,
            cut_height: Some(self.cut_height),
            window: self.window.clone(),
        };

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

    /// 侧栏占用的宽度：页面内容从这里开始
    pub fn inset(&self) -> f32 {
        SIDEBAR_GAP + if self.sidebar_expanded { SIDEBAR_PANEL } else { SIDEBAR_RAIL }
    }

    /// 侧栏展开的进度：0 为收起，1 为展开，切换时在 `SIDEBAR_MS` 内过渡
    pub fn expansion(window: &mut Window, cx: &App) -> f32 {
        let target = if Self::get(cx).sidebar_expanded { 1. } else { 0. };

        crate::ui::motion::tween(window, "sidebar", target, SIDEBAR_MS, crate::ui::motion::cubic_out)
    }

    /// 收起或展开侧栏
    pub fn toggle_sidebar(cx: &mut App) {
        let mut layout = Self::get(cx);
        layout.sidebar_expanded = !layout.sidebar_expanded;
        layout.save();
        crate::ui::toast::set_inset(cx, layout.inset());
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

    pub fn set_cut_height(height: f32, cx: &mut App) {
        let mut layout = Self::get(cx);
        let height = height.round().clamp(CUT_MIN_HEIGHT, CUT_MAX_HEIGHT);
        if layout.cut_height != height {
            layout.cut_height = height;
            layout.save();
            cx.set_global(layout);
        }
    }

    /// 记下窗口位置与大小
    pub fn set_window(rect: WindowRect, cx: &mut App) {
        let mut layout = Self::get(cx);
        if layout.window.as_ref() == Some(&rect) {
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
