//! 平台集成：单实例与链接转交、深链接协议登记、崩溃日志。界面不直接用这里的内容，只由 `main.rs` 在启动时接入

pub mod crash;
pub mod protocol;
pub mod single_instance;
