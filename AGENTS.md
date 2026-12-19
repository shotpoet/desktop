# desktop-native

- ShotPoet 桌面客户端的 Rust 原生实现，界面用 GPUI（`gpui-kit`），不含 Web 技术栈。工具链固定在 `rust-toolchain.toml`，`gpui` 要求高于 1.96 的 Rust。
- `crates/core` 是与界面无关的逻辑：站点配置、交接登录、会话、钥匙串与渠道凭证；`crates/app` 是 GPUI 界面与深链接入口。
- `crates/runner` 是进程内的本地执行器：直连各上游生成图片与视频并把产物写入本机目录（`Runner::check`、`execute`、`cancel`），上游适配在 `upstream/`，预览图与视频抽帧在 `thumbnail`，视频解码依赖系统的 FFmpeg 库；`localrun` 的 JSON 字段名与协议版本（任务协议 3、执行器协议 2）和旧客户端一致。
- 与主站共享的 `/api/desktop/*`、`/api/agent/local-tasks/*` 接口只增字段，保留现有语义；协议版本与旧客户端 `~/projects/shotpoet/desktop` 一致。
- 渠道 API Key 与 ComfyUI 工作流存系统钥匙串，渠道元数据存用户数据目录的 `credentials.json`。
- 登录会话令牌存用户数据目录的 `session` 文件（0600），启动时不访问钥匙串；钥匙串只在保存或使用渠道凭证时访问。
- 本机验证：`SHOTPOET_URL` 指向本机模拟站点，`SHOTPOET_SESSION` 直接给出会话令牌（二者仅调试构建生效），不走浏览器登录；`scripts/dev-bundle.sh` 生成 `.app`，用 `open -g -n --env SHOTPOET_URL=… --env SHOTPOET_SESSION=… target/dev/ShotPoet.app` 在后台启动，不抢焦点。验证交接登录流程时才打开浏览器。结束后清理临时进程。
