//! ShotPoet 桌面客户端的本地运行器：直连上游生成图片与视频，结果写入本机目录；
//! 取代旧客户端经标准输入输出交换 JSON 行消息的 Go 子进程，改为进程内的异步 API

pub mod localrun;
pub mod runner;
pub mod thumbnail;
pub mod upstream;
