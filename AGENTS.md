# desktop

## 提交与文档

- 所有提交信息均用英文，包括标题、正文、尾注和合并提交。按 `git-commit` 规范使用 Conventional Commits 格式。
- 贡献者只列实际参与的人员。作者、提交者、联合作者和贡献者名单中均不列 AI 助手或自动化工具，提交信息与 PR 描述不附工具署名。
- `README.md` 为默认英文版，`README.zh-CN.md` 为简体中文版。两份文件在标题下互相链接，内容同步更新。

## 设计规范

- `DESIGN.md` 是界面设计的唯一依据，包含颜色、字号、间距、圆角、投影、部件与动效。
- 更新设计时，必须先更新 `DESIGN.md`，再改代码。
- 做任何新功能，没有提前定好设计稿时，必须遵循 `DESIGN.md`，只用其中已有的样式、部件与动效。

## 项目结构与开发

- ShotPoet 桌面客户端的 Rust 原生实现，主窗口用 GPUI（`gpui-kit`），专业剪辑使用内嵌的 Slint 界面。工具链固定在 `rust-toolchain.toml`，`gpui` 要求高于 1.96 的 Rust。
- `crates/core` 是与界面无关的逻辑：站点配置、交接登录、会话、钥匙串与渠道凭证；`crates/app` 是 GPUI 界面与深链接入口。
- `crates/runner` 是进程内的本地执行器：直连各上游生成图片与视频并把产物写入本机目录（`Runner::check`、`execute`、`cancel`），上游适配在 `upstream/`，预览图与视频抽帧在 `thumbnail`，视频解码依赖系统的 FFmpeg 库；`localrun` 的 JSON 字段名与协议版本（任务协议 3、执行器协议 2）和旧客户端一致。
- `crates/engine` 是剪辑方案的合成引擎，预览、播放和导出共用：把 `crates/editor` 的时间线翻译成 Concat 引擎的片段（`Scene`），由它解码、在显卡上合成、混音和编码。`effects/` 是自带的效果包（`effect.toml` 与 `effect.wgsl`），编入程序，启动后写入缓存目录的 `engine/`。文字片段用系统字体渲染成透明 PNG 叠加。
- 专业剪辑在 `crates/app/src/studio` 中接入主窗口，GPUI 负责输入、主题、加载画面、项目素材、本机工程和发布操作。界面按 `DESIGN.md` 的「专业剪辑」一节在 Concat 仓库中实现，嵌入时的样式由 `Theme.host.active` 控制，新界面元素尽量放在独立文件中。`crates/engine/src/studio` 负责原生工程转换、素材来源与发布快照。仅 `crates/engine` 引用 `concat` 和 `concat_*`。侧栏「剪辑」打开工程列表，可搜索、排序、重命名或新建工程。新建时可指定画幅、分辨率和帧率。工程清单在后台读取，封面按可见范围加载。本机工程保存在用户数据目录的 `studio/local/` 下，按站点、账号和工作区隔离。工作台和画布共用「专业剪辑」入口，工程保存在 `studio/projects/` 下，另按项目和方案隔离。原方案用于初始化和新建，发布只回传成片。
- Concat 的源码来自 `https://github.com/shotpoet/Concat` 的 `shotpoet` 分支，使用 `embedded` 功能。依赖通过 `rev` 固定到同一提交，源码保留在独立仓库。升级步骤如下。
  1. 在 fork 中核对上游版本和嵌入接口。将 `crates/engine/Cargo.toml` 的所有 Concat 依赖和根 `Cargo.toml` 中 `[patch.crates-io]` 的 `rev` 改成完整的提交哈希，运行 `cargo update -p concat-host`。
  2. 对照 fork 的 `src/Cargo.toml` 核对 `wgpu-core`、`wgpu-hal`、`i-slint-renderer-skia`、`whisper-rs-sys` 补丁，对照 `scripts/ci/deps.lock` 和 `ffmpeg-the-third` 的版本核对 `packaging/onnx/versions.env` 与工作区依赖。
  3. 同步 `packaging/engine/NOTICE.md` 和 `packaging/engine/LICENSES-STUDIO.txt`，组件、模型或素材有增减时更新「关于」页的名单 `crates/app/src/account/about.rs`。效果包译名写入 `crates/app/assets/locales/*/effects.json`，键为包标识去掉 `concat.`，自带效果包为 `shotpoet-<名称>`，分类、参数、选项、参数分组和文字样式用英文标签的小驼峰形式，普通剪辑台与专业剪辑共用，缺少时显示上游英文。专业剪辑的其余文案写在 fork 的 `locales/`，只在嵌入时使用的键以 `host.` 开头。
  4. 运行 `cargo test --workspace --locked`，在两个剪辑界面核对预览、播放与导出，确认本机工程可重新打开，工作台与画布可发布成片。
- 效果包、蒙版、混合模式、变速曲线、抠像与防抖存在片段的 `fx` 字段（`crates/editor/src/fx.rs`），主站原样保存，网页端不显示。转场包以 `fade` 为基础转场，只用于主轨接缝。`Item` 与 `Fx` 保留读到的未知字段。
- 抠像与防抖先分析素材（`Scene::preparation`），预览在后台完成后重新打开，导出在渲染前完成。结果与模型存在缓存目录的 `engine/`。
- `crates/exporter` 把剪辑方案导出成 MP4：画面与声音由 `crates/engine` 渲染，再调用 ffmpeg 可执行文件统一响度并封装，AI 标识也由它写入。ffmpeg 依次取显式指定的路径、环境变量 `SHOTPOET_FFMPEG`、应用可执行文件旁的 `ffmpeg`、`PATH` 里的 `ffmpeg`；ffprobe 取 `SHOTPOET_FFPROBE`、ffmpeg 同目录、`PATH`。素材由调用方通过 `SourceResolver` 准备成本地文件，导出器不下载。端到端测试用 `lavfi` 生成素材，没有 ffmpeg 时自动跳过，设 `SHOTPOET_TEST_KEEP=<目录>` 可保留成片。
- `crates/editor` 是剪辑方案的时间线模型与规则（保存的 JSON 与旧客户端互通）：布局、关键帧取值、分割、复制、修剪、吸附、字幕与转写辅助；`crates/player` 是单个素材的解码与播放（`probe`、`Decoder`、`Player`、`waveform`、`filmstrip`），与界面无关，依赖系统 FFmpeg 库与 `cpal`；`crates/local` 是本地任务：工作目录与资产索引、云端产物下载、任务认领与回报循环。
- `crates/app/src` 按区域分模块：`root`、`login`、`shell`（悬浮侧栏与页面切换）、`workspace/`（工作台外框与阶段卡外壳）、`chat/`（对话栏）、`stages/{script,assets,storyboard,editing}`（画布的四个阶段，各自一个视图实体）、`pages/`（首页、画布页与项目管理）、`account/`（账户菜单与设置）、`ui/`（共用部件）、`store/`（`AppStore`，各区域的状态与云端动作写在 `store/<区域>.rs`）、`theme`（色板与字号，深浅色以 gpui-component 的主题模式为准）、`i18n`（语言包取自旧客户端）。界面还原与验证的做法见 `UI-GUIDE.md`。
- 与主站共享的 `/api/desktop/*`、`/api/agent/local-tasks/*` 接口只增字段，保留现有语义；协议版本与Electron 客户端 `~/projects/shotpoet/desktop-electron` 一致。
- 用户数据目录一律取 `shotpoet_core::paths::data_dir()`（命令行 `--user-data-dir=<目录>` 可换成指定目录，用于隔离数据与实例），不要直接用 `ProjectDirs`；日志目录取 `paths::log_dir()`，未捕获的 panic 写入其中的 `crash.log`。
- 渠道 API Key 与 ComfyUI 工作流存系统钥匙串，渠道元数据存用户数据目录的 `credentials.json`。
- 登录会话令牌存用户数据目录的 `session` 文件（0600），启动时不访问钥匙串；钥匙串只在保存或使用渠道凭证时访问。
- 本机验证：`SHOTPOET_URL` 指向本机模拟站点，`SHOTPOET_SESSION` 直接给出会话令牌（二者仅调试构建生效），不走浏览器登录；`scripts/dev-bundle.sh` 生成 `.app`，用 `open -g -n --env SHOTPOET_URL=… --env SHOTPOET_SESSION=… target/dev/ShotPoet.app` 在后台启动，不抢焦点。验证交接登录流程时才打开浏览器。结束后清理临时进程。

## 打包与发布

- 版本号只在根 `Cargo.toml` 的 `workspace.package.version`。发版时更新版本与 `Cargo.lock`，在 `packaging/notes/v<版本>.md` 按功能分组，用中文列表写明用户可见的变化、修复和安装注意事项。提交后推送 `v<版本>` 标签，`release.yml` 把该文件写入 GitHub Release 正文。应用标识 `ai.shotpoet.desktop`，协议 `shotpoet://`。
- 发行包由 `packaging/` 下的脚本生成，产物在 `packaging/dist/<平台>-<架构>/`，文件名与 `core::update::Asset::classify` 的识别规则一致：
  - macOS：`packaging/macos/build.sh [--arch arm64|x64]` 生成 `ShotPoet.app`、`ShotPoet-<版本>[-arm64].dmg`、`ShotPoet-<版本>[-arm64]-mac.zip`。`CODESIGN_IDENTITY` 未设置或为 `-` 时 ad-hoc 签名（不启用 hardened runtime，不公证）；设置真实身份后启用 hardened runtime，并在提供 `NOTARY_PROFILE` 或 `APPLE_ID`、`APPLE_TEAM_ID`、`APPLE_APP_PASSWORD` 时公证并装订。`scripts/dev-bundle.sh` 只用于开发的最小包。
  - Windows：`packaging/windows/build.ps1` 生成 `ShotPoet-Setup-<版本>.exe`（NSIS，仅 x64，按用户安装到 `%LOCALAPPDATA%\Programs\ShotPoet`，安装时写 `HKCU\Software\Classes\shotpoet` 协议项）。选 NSIS 而不是 WiX：更新流程需要自定义静默参数（`/S /UPDATE /PID=<进程号>`，等应用退出后覆盖安装并重启），NSIS 一个脚本即可做到并产出 `.exe`；WiX 产出 `.msi`，更新检查与旧客户端的 `.exe` 命名都要改。设置 `WINDOWS_CERT_PFX_BASE64` 与 `WINDOWS_CERT_PASSWORD` 时用 `signtool` 签名。
  - Linux：`packaging/linux/build.sh [--arch x64|arm64]` 生成 `ShotPoet-<版本>[-arm64].AppImage` 与 `shotpoet_<版本>_<amd64|arm64>.deb`，必须在对应架构的机器上构建。布局为 `bin/{shotpoet,ffmpeg,ffprobe}` 与 `lib/*.so*`，rpath 为 `$ORIGIN/../lib`。deb 的 `.desktop` 带 `MimeType=x-scheme-handler/shotpoet`；AppImage 启动时由 `platform::protocol` 把指向 `$APPIMAGE` 的 `.desktop` 写入用户目录并登记协议。
- 图标在 `packaging/icons/`，由 `icon.svg` 经 `generate.sh` 生成（需要 `rsvg-convert`、ImageMagick、`iconutil`），改图标后重新生成并提交。
- ffmpeg 只分发 LGPL 构建，脚本、版本与许可证说明在 `packaging/ffmpeg/`：`fetch.sh <目标>` 准备 `out/<目标>/`（macOS 从官方源码构建，Windows 与 Linux 下载固定标签的 BtbN LGPL 共享库构建，均校验 SHA-256），打包脚本把 `ffmpeg`、`ffprobe` 与共享库放进安装包；macOS 用 `install_name_tool` 把库收集到 `Contents/Frameworks` 并改成 `@rpath`。升级 ffmpeg 时同步改 `versions.env`，并确认 `ffmpeg-the-third` 支持新的主版本。发布构建中，macOS 与 Windows 设 `FFMPEG_DIR=<out>`，Linux 设 `PKG_CONFIG_PATH=<out>/lib/pkgconfig`。macOS 最低支持 macOS 15，由 `Info.plist.in` 声明。主程序、媒体工具与动态库要求的系统版本不能高于它，打包脚本会检查。
- 专业剪辑的在线素材在 `packaging/library/`，增减素材、更新字体与发布的步骤见该目录的 `README.md`，制作要求见 `DESIGN.md` 的「在线素材」。客户端从站点的 `/studio-library/` 读取签名目录，根公钥为 `crates/app/src/studio/mod.rs` 的 `LIBRARY_ROOT`。素材修改后递增版本号，许可不明的字体标 `publish = false`。调试时把打包结果放在 `SHOTPOET_URL` 指向的本机站点。
- ONNX Runtime 由 `crates/engine` 的依赖带入，脚本、版本与校验和在 `packaging/onnx/`：`fetch.sh <目标>` 从微软的 NuGet 包取出 `out/<目标>/lib/`。Windows 与 Linux 编译时设 `ORT_LIB_LOCATION=<out>/lib` 和 `ORT_PREFER_DYNAMIC_LINK=1`，动态库随包安装。macOS x64 的动态库放在 `Contents/Frameworks/libonnxruntime.dylib`，首次使用时加载。macOS arm64 静态链接，不需要准备。Concat 与 ONNX Runtime 的来源和许可见 `packaging/engine/NOTICE.md`。
- 单实例与链接转交在 `crates/app/src/platform/single_instance.rs`：第一个实例持有锁文件并监听本地套接字，后启动的实例把命令行转交后退出，套接字与锁按数据目录区分。调试构建默认不启用，设 `SHOTPOET_SINGLE_INSTANCE=1` 开启。macOS 的链接走 `open-url`。
- 更新的非界面部分在 `crates/core/src/update_install.rs`：`plan` 选安装包与方式，`Downloader::download` 带进度、取消与断点续传并校验大小与 SHA-256，`install` 启动脱离当前进程的安装步骤，调用后界面应立即退出应用；macOS 只用 `open_release_page` 打开发布页。发布工作流同时上传 `SHA256SUMS.txt`。
- 格式：根目录 `rustfmt.toml`（edition 2024、`max_width = 140`、`use_small_heuristics = "Max"`），提交前 `cargo fmt --all`。
- 工作流 `ci.yml` 在推送 `master` 与 PR 时运行三平台 Clippy、测试和格式检查。推送 `v*` 标签或手动运行 `release.yml` 时，GitHub 托管的运行器并行构建 macOS arm64 与 x64、Windows x64、Linux x64 与 arm64 的安装包。发布任务使用 `GITHUB_TOKEN` 在 `shotpoet/desktop` 创建草稿，上传 9 个安装包、`SHA256SUMS.txt` 与 `latest.json`，核对附件名称和 SHA-256 后公开。手动运行默认勾选 `build_only`，只打包并校验，取消勾选后正式发布。推送标签触发的运行只负责在 `master` 上启动同一工作流，构建与发布进度看 `master` 的那次运行。
- Cargo 依赖缓存只在 `master` 的运行中保存，检查与发布各自每个平台保留最新一份，其他分支和 PR 只读取。缓存前用 `cargo clean --workspace` 去掉自身代码的产物，更换 Rust 版本后重新积累。
- macOS 签名与公证使用仓库机密（缺省时临时签名），包括 `CODESIGN_IDENTITY`、`APPLE_CERTIFICATE_P12_BASE64`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_ID`、`APPLE_TEAM_ID`、`APPLE_APP_PASSWORD`。Windows 签名可配置 `WINDOWS_CERT_PFX_BASE64`、`WINDOWS_CERT_PASSWORD`。
- 手动步骤：申请 Developer ID 证书与 Windows 代码签名证书并写入机密；发版后检查草稿已公开且 `releases/latest` 指向新版本；Windows 与 Linux 的安装包、静默更新需要在对应系统上装一次验证。
