# ShotPoet 原生桌面客户端

[English](README.md) | 简体中文

ShotPoet 使用 Rust 和 GPUI 构建，支持 macOS、Windows 和 Linux。Agent 工作台包含剧本、资产、故事板和剪辑四个阶段。画布支持节点编辑、生成和多人协作。客户端通过 [ShotPoet](https://shotpoet.ai) 同步项目与对话，可在本机执行生成任务、预览素材并导出 MP4。

## 磁盘资源库与团队协作

在账户菜单中选择个人或团队工作区，再从账户菜单或工作台右下角打开「磁盘资源库」。每个工作区单独设置保存位置。团队成员选用同一个共享目录后，可在项目中读取其他成员已同步的文件。个人和团队请使用不同目录。

- 本机或已挂载的共享目录可通过「选择文件夹」选定，也可输入绝对路径。目录需允许创建、写入、重命名和删除文件。
- 使用 SMB 时，Windows 可输入 `\\nas\Media`。macOS 和 Linux 可输入 `smb://nas.local/Media`，在系统文件管理器中连接后选择挂载目录。账号和密码由系统管理。
- 使用 NFS 或 WebDAV 时，先在系统中挂载共享目录，再选择对应路径。

选定资源库后，客户端自动保存此后发起的 Agent 和画布生成任务的原文件。每个项目下的 `images`、`videos`、`audio` 和 `exports` 目录分别存放图片、视频、音频和本地导出的成片。`.shotpoet` 目录存放资源库标识与共享索引，请保留。客户端仅同步项目中的生成结果，目录里的其他文件不会自动上传。

共享目录断开时，客户端暂停写入。重新挂载原目录后，客户端自动补齐缺失的生成结果，也可点击「立即同步」手动检查。个人工作区的自带渠道任务先将生成结果写入本机，资源库恢复连接后再转存。导出成片写入失败时，界面会显示保留在本机的文件路径。

## 原生画布

在侧栏点击「画布」，选择或新建项目。画布项目可关联 Agent 项目。在故事板中将段落「发送到画布」后，点击「打开画布」即可在客户端定位到对应节点。点击画布左上角的返回按钮可回到原页面。

- 双击空白处新增节点，点击节点编辑内容与生成参数。拖动右侧端口到草稿可连线，拖到空白处可继续创建下游节点。双击已生成的媒体可预览。
- 拖动空白处框选，按住空格拖动平移，触控板双指捏合缩放。自由摆放模式下可以拖动节点，自动排版模式按来源排列。按 `M` 切换缩略导航图。
- 选中图片后，可用画笔、橡皮、矩形和套索编辑蒙版，支持反选与撤销。选择「局部重绘」并填写提示词，或直接擦除选区。选择「扩图」后可拖动边框调整范围。生成结果作为新节点加入画布。
- 在「多角度」或「灯光」中调整机位或光照，检查下游草稿和合计积分后再批量生成。
- 选中图片、视频或音频节点后，可将素材送入时间线。拖动顶边调节高度，展开后可进行多轨剪辑。支持切换剪辑方案、设置画幅、智能粗剪、转写对白、擦除字幕和替换来源已更新的片段。客户端在本机渲染 MP4，上传到工作区后加入画布。成片保存到所选磁盘资源库，未选库时保存到下载目录。
- 点击右上角的 Agent 图标可在当前画布中对话。团队成员打开同一画布后可查看彼此的指针和选择，按 `C` 添加评论。每位成员的视口位置和缩放比例单独保存在本机。
- 点击画布顶栏的「磁盘资源库」可设置当前工作区的保存位置。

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

`SHOTPOET_URL` 和 `SHOTPOET_SESSION` 仅在调试构建中生效。「故事板验证」项目包含多种段落状态，「二百个段落」项目可用于检查长列表滚动。模拟站点的项目改动保存在进程内。添加模拟数据或接口的方法见[模拟站点插件](scripts/mock_plugins/README.zh-CN.md)。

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
2. 参照 [v0.7.0 的更新日志](packaging/notes/v0.7.0.md)，在 `packaging/notes/v<版本>.md` 中用中文编写更新日志。按功能分组列出用户可见的变化、问题修复和安装注意事项，每项以连字符和空格开头。文件内容会显示在 GitHub Release 正文中。
3. 提交并推送后，给该提交打上 `v<版本>` 标签并推送标签。[发布工作流](https://github.com/shotpoet/desktop/actions/workflows/release.yml) 在 [desktop-releases](https://github.com/shotpoet/desktop-releases/releases) 创建草稿或复用同版本草稿，校验 9 个安装包和 2 份清单后公开。已发布的版本不会被覆盖。

手动运行默认勾选 `build_only`，安装包和校验清单保留在 Actions 中 14 天。取消勾选会发布所选提交对应的版本。正式发布需要仓库机密 `RELEASES_TOKEN`，令牌对 `shotpoet/desktop-releases` 需要 `Contents` 读写权限。

## 许可证

ShotPoet 桌面客户端采用 [GNU Affero 通用公共许可证第 3 版](LICENSE)（仅限第 3 版，`AGPL-3.0-only`）。第三方组件按各自的许可证分发。安装包中 FFmpeg 程序与共享库的授权见 [FFmpeg 许可证说明](packaging/ffmpeg/NOTICE.md)。
