//! 平台集成：单实例与链接转交、深链接协议登记、崩溃日志、减弱动态效果，以及 macOS 的菜单与退出核对

pub mod crash;
#[cfg(target_os = "macos")]
pub mod menu;
pub mod motion;
pub mod protocol;
pub mod single_instance;
#[cfg(target_os = "macos")]
pub mod terminate;
