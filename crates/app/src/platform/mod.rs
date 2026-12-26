//! 平台集成：单实例与链接转交、深链接协议登记、崩溃日志与 macOS 菜单

pub mod crash;
#[cfg(target_os = "macos")]
pub mod menu;
pub mod protocol;
pub mod single_instance;
