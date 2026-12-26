# ShotPoet 原生桌面客户端

ShotPoet 使用 Rust 和 GPUI 构建，支持 macOS、Windows 和 Linux。工作台包含剧本、资产、故事板和剪辑四个阶段。客户端通过 [ShotPoet](https://shotpoet.ai) 同步项目与对话，可在本机执行生成任务、预览素材并导出 MP4。

## 构建与运行

安装 Rust 工具链管理器 `rustup`，在仓库根目录运行 `rustup show`。工具链版本由 [rust-toolchain.toml](rust-toolchain.toml) 指定。

播放和抽帧需要 FFmpeg 共享库和开发头文件，导出需要 `ffmpeg` 与 `ffprobe`。各平台依赖和环境变量见 [CI 配置](.github/workflows/ci.yml)。

| 平台 | 开发环境 |
| --- | --- |
| macOS | 安装 Xcode 命令行工具，运行 `brew install pkg-config ffmpeg`。 |
| Linux | 安装 Clang、pkg-config、ALSA、字体和窗口系统开发库。使用仓库提供的 FFmpeg 时，将 `PKG_CONFIG_PATH` 指向其 `lib/pkgconfig`，将 `LD_LIBRARY_PATH` 指向其 `lib`。 |
| Windows | 使用 MSVC 工具链和 LLVM。将 `LIBCLANG_PATH` 指向 LLVM 的 `bin`，将 `FFMPEG_DIR` 指向 FFmpeg 根目录，并把 FFmpeg 的 `bin` 加入 `PATH`。 |

```sh
cargo build --locked -p shotpoet
cargo run --locked -p shotpoet
```

浏览器登录完成后，系统通过 `shotpoet://` 将登录结果交给客户端。macOS 开发环境可运行 `scripts/dev-bundle.sh` 生成并注册 `target/dev/ShotPoet.app`。

## 使用本地模拟数据

在仓库根目录打开两个终端。第一个终端运行模拟站点，默认监听 `127.0.0.1:29021`。

```sh
python3 -B scripts/mock_site.py
```

第二个终端使用 Bash 或 Zsh 启动调试版，指定独立的数据目录。

```sh
SHOTPOET_URL=http://127.0.0.1:29021 \
SHOTPOET_SESSION=mock-session-token \
SHOTPOET_LANG=zh-CN \
cargo run --locked -p shotpoet -- --user-data-dir=target/mock-data
```

`SHOTPOET_URL` 和 `SHOTPOET_SESSION` 仅在调试构建中生效。「故事板验证」项目包含多种段落状态，「二百个段落」项目可用于检查长列表滚动。模拟站点的项目改动保存在进程内。

## 检查与打包

媒体测试使用带 `libx264` 的 FFmpeg 命令行生成测试素材。发行包使用 LGPL 构建，版本及来源见 [FFmpeg 说明](packaging/ffmpeg/NOTICE.md)。

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

安装包由 [macOS](packaging/macos/build.sh)、[Windows](packaging/windows/build.ps1) 和 [Linux](packaging/linux/build.sh) 各自的脚本生成。构建参数与产物路径见[发布工作流](.github/workflows/release.yml)。

## 发布桌面客户端

1. 在 `Cargo.toml` 的 `workspace.package.version` 设置版本号，运行 `cargo check -p shotpoet` 更新 `Cargo.lock`。
2. 参照 [v0.7.0 的更新日志](packaging/notes/v0.7.0.md)，在 `packaging/notes/v<版本>.md` 按功能分组，用 `- ` 列出用户能看到的变化、问题修复和安装注意事项。文件内容会显示在 GitHub Release 正文中。
3. 提交并推送后，给该提交打上 `v<版本>` 标签并推送标签。[发布工作流](https://github.com/shotpoet/desktop-native/actions/workflows/release.yml) 在 [desktop-releases](https://github.com/shotpoet/desktop-releases/releases) 创建草稿或复用同版本草稿，校验 9 个安装包和 2 份清单后公开。已发布的版本不会被覆盖。

手动运行默认勾选 `build_only`，安装包和校验清单保留在 Actions 中 14 天。取消勾选会发布所选提交对应的版本。正式发布需要仓库机密 `RELEASES_TOKEN`，令牌对 `shotpoet/desktop-releases` 需要 `Contents` 读写权限。
