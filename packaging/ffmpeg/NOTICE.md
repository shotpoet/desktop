# FFmpeg 许可证说明

ShotPoet 安装包带有 FFmpeg 的可执行文件（`ffmpeg`、`ffprobe`）与共享库（`libavcodec`、`libavformat`、`libavutil`、`libswscale`、`libswresample`、`libavfilter`、`libavdevice`），遵循 GNU LGPL v3 许可（全文见同目录的 `LICENSE-LGPL-3.0.txt`）。

## 分发方式

- 只分发 LGPL 构建：`--disable-gpl --disable-nonfree`，不含 `libx264`、`libx265` 等 GPL 组件与 `libfdk-aac` 等 nonfree 组件。
- 客户端经动态链接使用 FFmpeg 库（`crates/engine`、`crates/player`、`crates/runner` 链接 libav），导出封装与写入 AI 标识时调用 `ffmpeg` 可执行文件（`crates/exporter`），没有静态链接，也没有修改 FFmpeg 源码。
- 用户可以替换 FFmpeg：把兼容版本的共享库放进安装目录同名位置，或设置环境变量 `SHOTPOET_FFMPEG`、`SHOTPOET_FFPROBE` 指向自己的可执行文件。
- 各平台的位置：macOS 为 `ShotPoet.app/Contents/MacOS/{ffmpeg,ffprobe}` 与 `Contents/Frameworks/*.dylib`；Windows 为安装目录下的 `ffmpeg.exe`、`ffprobe.exe` 与 `*.dll`；Linux 为 `<安装目录>/bin/{ffmpeg,ffprobe}` 与 `<安装目录>/lib/*.so*`。

## 来源与源码

版本与校验和固定在 `versions.env`，获取脚本是 `fetch.sh`：

| 平台 | 来源 |
| --- | --- |
| macOS | 官方源码 `https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz`，由 `build-macos.sh` 在打包机上构建，配置选项见该脚本，只用系统库、VideoToolbox 与 AudioToolbox |
| Windows、Linux | BtbN 的 LGPL 共享库构建（`https://github.com/BtbN/FFmpeg-Builds`，固定发布标签见 `versions.env`），构建配置可用 `ffmpeg -version` 查看，源码与构建脚本都在该仓库与 `https://git.ffmpeg.org/ffmpeg.git` 对应提交 |

收到 ShotPoet 安装包的人可向 `support@shotpoet.ai` 索取与安装包所含 FFmpeg 对应的源码与构建配置。

## 编码器

LGPL 构建没有 `libx264`，H.264 编码取各平台的实现：macOS 为 `h264_videotoolbox`，Windows 为 `h264_mf`（Media Foundation），Linux 为 BtbN 构建内置的 `libopenh264`。合成引擎在 Windows 与 Linux 上优先使用显卡的编码器，`Toolchain::pick_encoder` 为 AI 标识的写入选择编码器。H.264 等编码格式可能涉及专利许可，发行方与使用者需自行确认所在地区的要求；OpenH264 的专利授权只覆盖 Cisco 分发的二进制，BtbN 构建自行编译的 `libopenh264` 不在其内。
