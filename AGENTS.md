# desktop-native

- ShotPoet 桌面客户端的 Rust 原生实现，界面用 GPUI（`gpui-kit`），不含 Web 技术栈。工具链固定在 `rust-toolchain.toml`，`gpui` 要求高于 1.96 的 Rust。
- `crates/core` 是与界面无关的逻辑：站点配置、交接登录、会话、钥匙串与渠道凭证；`crates/app` 是 GPUI 界面与深链接入口。
- 与主站共享的 `/api/desktop/*`、`/api/agent/local-tasks/*` 接口只增字段，保留现有语义；协议版本与旧客户端 `~/projects/shotpoet/desktop` 一致。
- 会话令牌与渠道 API Key 只存系统钥匙串，渠道元数据存用户数据目录的 `credentials.json`。
- 本机验证：`SHOTPOET_URL` 指向本机模拟站点（仅调试构建生效），`scripts/dev-bundle.sh` 生成带 `shotpoet://` 协议的 `.app`，用 `open -n --env SHOTPOET_URL=… target/dev/ShotPoet.app` 启动；结束后清理钥匙串条目与临时进程。
