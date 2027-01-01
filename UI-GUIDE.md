# 界面开发指南

功能与旧客户端（Electron + React，`~/projects/shotpoet/desktop-electron`）逐项对齐。侧栏、首页、画布页、剪辑页与共用部件按客户端设计稿实现，规格见「外观规格」；其余界面的布局与旧界面一致，按钮、弹层与输入框用共用部件。
旧代码只读，不要改。云端是 `~/projects/shotpoet/shotpoet`（只读参考，不要改）。

## 代码结构（`crates/app/src`）

```
main.rs root.rs login.rs shell.rs        根视图、登录页、登录后的外框（页面切换）
shell/sidebar.rs                         悬浮侧栏
theme.rs i18n.rs assets.rs images.rs     色板与字号、多语言、嵌入资源、带会话的预览图缓存
ui/                                      共用部件；优先用已套用品牌主题的 gpui-component 部件，没有现成的再在这里新增，一个部件一个文件
store/                                   AppStore：项目、对话、消息、工作台数据与云端动作；各区域的状态与动作写在 store/<区域>.rs 的 `impl AppStore` 里
chat/                                    对话栏
stages/{script,assets,storyboard,editing} 画布的四个阶段，每个阶段一个视图实体
workspace/                               工作台外框：对话栏 + 画布（阶段页签、点阵背景、视图控制）
account/                                 账户菜单、账户管理弹窗、积分抽屉、更新提示
pages/                                   整页内容：首页（`start` 与创作区 `ticket`、`composer`）、画布页、新建项目对话框
```

`crates/core` 是云端接口层（类型化的 async 方法，`shotpoet_core::agent::*`、`api::*`）；需要的接口缺失时在 `crates/core` 里补（`api/` 或 `agent/` 目录，一组接口一个文件），并带模拟服务测试。
`crates/{local,runner,exporter,editor,player}` 是本地任务、生成、导出、时间线模型与播放引擎，界面调用它们，不要在界面里重写。

## 外观规格

- 侧栏是悬浮面板，距窗口边缘 8px。收起时宽 64px，只显示图标，悬停显示名称与快捷键；展开时宽 240px，列出项目与对话。宽度取 `Layout::inset()`，动画进度取 `Layout::expansion()`，展开状态随布局保存。首页、画布、剪辑对应 ⌘1、⌘2、⌘3。
- 首页、画布页、剪辑页的顶栏用 `chrome::page_bar()`，内容宽度用 `chrome::page_width()`，标题用 `paper::title()`，搜索框用 `ui::search`。
- 项目卡片用 `ui::paper::Paper`，新建卡片用 `paper::create()`，加载占位用 `paper::skeleton()`，列数用 `paper::columns()`。
- 页面标题用 `theme::SERIF`（`ShotPoet Serif`）。字体是思源宋体的子集，只含常用字与界面用字；项目名、对话等用户内容用正文字体。新增衬线文案时核对字形是否在子集中。
- 悬浮面板的底色与描边取 `Palette::panel()`、`panel_border()`，凹陷区取 `well()`，投影取 `floating()`，选中滑块取 `slider()`。
- 按钮、标签与提示条是圆角矩形：高 16px 的圆角 5px，20px 的 6px，24px 的 8px，28px 的 9px，32px 的 10px，36px 与 40px 的 12px，48px 的 14px，36px 的图标按钮 10px。圆形只用于头像、开关、滑块与进度条、色块、勾选标记、计数角标、状态点与播放按钮。
- 分段控件与阶段页签的选中块滑动切换。弹层从触发侧移入并淡入，按 Esc 或点击弹层以外的位置关闭。动效用 `ui/motion.rs`，同一列表里的多个元素用 `element_tween`。

## 还原界面的方法

1. 对照旧界面源码：`~/projects/shotpoet/desktop-electron/ui/src/`（Tailwind 类名换算：间距单位 4px，`h-13`=52px，`w-62`=248px，`gap-2`=8px，`rounded-12` 即 12px；字号与行高见 `theme.rs` 的 `Typography`，取值同 `index.css`；颜色见 `theme.rs` 的 `Palette`，深浅色跟随系统）。
2. 对照旧界面的实际渲染：`REFERENCE_PORT=<你的端口> MOCK_PORT=<你的端口> scripts/reference.sh start` 在 `http://127.0.0.1:<REFERENCE_PORT>` 提供按桌面客户端布局渲染的旧界面，接本机模拟站点。在内置浏览器里**自己新开一个标签页**（`tabs_create`，不要动别人的标签），访问一次 `http://127.0.0.1:<REFERENCE_PORT>/agent` 后执行
   `document.cookie='sp_session=mock-session-token; path=/'; localStorage.setItem('sp-language','zh-CN')`，视口设为 1280x800（`resize_window`），再访问 `http://127.0.0.1:<REFERENCE_PORT>/agent/p1`。截图并排对比：尺寸、间距、字号、颜色、圆角、阴影、图标、动效、悬停与选中态都要一致。数据不够时给模拟站点加插件数据（见下）。
3. 原生界面的截图用界面驱动，不依赖屏幕解锁，不抢焦点（见下）。每个页面、每种状态都截图，与旧界面对照后再改，直到肉眼看不出差别。

## 界面驱动（验证用，调试构建）

```
scripts/run-driven.sh SHOTPOET_DRIVER_HIDDEN=1 SHOTPOET_URL=http://127.0.0.1:29021 SHOTPOET_SESSION=mock-session-token SHOTPOET_LANG=zh-CN
scripts/drive.py /tmp/shotpoet-driver-$(basename $PWD).sock 'wait 1500' 'click 100 132' 'wait 1000' 'screenshot /tmp/a.png'
```

命令（一行一条，每条回一行 JSON）：`windows`、`click X Y`（窗口内逻辑像素）、`click id:… / label:…`（只能找到 gpui-kit 组件，自绘 div 用坐标）、`move`、`down`、`up`、`drag X Y X Y`、`scroll X Y dx dy`、`key cmd-a`、`type 文字`、`wait 毫秒`、`resize 1280 800`、`appearance dark|light`、`screenshot 路径`、`record …`、`quit`。窗口不可见时只在截图、驱动命令时才绘制，所以操作后先 `wait` 再 `screenshot`。
`SHOTPOET_DRIVER_HIDDEN=1` 让调试构建在启用界面驱动时创建不可见窗口，播放时不输出声音。验证播放一律用隐藏实例，声音用导出文件的波形或电平核对，不外放。多客户端验证时，每个实例使用单独的驱动套接字和 `--user-data-dir`。

`SHOTPOET_SESSION` 直接注入模拟会话，`SHOTPOET_LANG` 指定语言，`SHOTPOET_URL` 指向模拟站点；**开发中不要走浏览器登录，不要用 `open` 前台启动应用**（会抢用户焦点）。`run-driven.sh` 会按 worktree 目录名生成套接字、进程号文件与日志，多个代理同时运行互不影响；结束用 `scripts/stop-driven.sh`（只按进程号结束，**不要用 `pkill -f` 按名字杀进程**，会误杀别人的）。

## 端口分配（多个代理同时运行，务必用自己的）

| 区域 | MOCK_PORT | REFERENCE_PORT |
| --- | --- | --- |
| chat | 29031 | 2931 |
| script | 29032 | 2932 |
| assets | 29033 | 2933 |
| storyboard | 29034 | 2934 |
| editing | 29035 | 2935 |
| preview | 29036 | 2936 |
| account | 29037 | 2937 |
| frame | 29038 | 2938 |

驱动运行时 `SHOTPOET_URL=http://127.0.0.1:<MOCK_PORT>`。

## 模拟站点

`python3 scripts/mock_site.py`（端口取 `MOCK_PORT`，默认 29021；多个代理请各用自己的端口，如 `MOCK_PORT=29031`，同时 `SHOTPOET_URL` 与 `SHOTPOET_BACKEND` 对应修改）。
扩展数据与接口写进 `scripts/mock_plugins/<区域>.py`：导出 `handle(method, path, query, body, state)`，返回 `(状态码, JSON)` 或 `None`。数据形状必须取自云端的真实序列化结构（`shotpoet/internal/server/*.go`、`internal/agent/serialize.go`），旧界面能用同一份数据渲染才算对。不要改 `mock_site.py` 本体，除非是通用修复。

## 约定

- 所有界面文案用 `i18n::t("键")`、`t_with("键", &[("name", ..)])`，键与旧界面的语言包一致（`crates/app/assets/locales/<语言>/<分区>.json`，分区名即键的第一段）；侧栏与首页的文案在 `desktop.json`，新增文案补齐五种语言。服务端的英文提示用 `translate_server`。
- 颜色、阴影只取 `cx.theme()`（`Palette`），不要写死色值；字号用 `Typography` 的 `t_body()` 等；图标用 `ui::icon(名称, 尺寸, 颜色)`（GPUI 的 SVG 不继承父元素文字颜色，必须显式给色），图标名与旧界面一致，素材在 `assets/icons`。
- 深色模式也要对：驱动命令 `appearance dark` 切换后截图检查。
- 窗口左上角的红绿灯占位用 `ui::TRAFFIC_LIGHTS`，可拖动区域用 `window_control_area(WindowControlArea::Drag)`。
- 注释用中文，只陈述现状，不写变更历史；提交信息用英文，不带 AI 署名；用户界面不写安抚式、营销式文案。
- 只改自己区域的文件；共用文件（`main.rs`、`store/mod.rs`、`stages/mod.rs`、`ui/mod.rs`、`Cargo.toml`）只做必须的最小改动（加一行 `mod`、加依赖）。需要共用部件时先看 `ui/` 下有没有，没有就自己新建并写清楚。
- GPUI 渲染时不要持有对 `cx` 的借用再调用 `cx.listener`（先把数据克隆出来）；闭包里的数据拷贝要小；列表很长时用虚拟列表。
- 每完成一块，`cargo build -p shotpoet --features driver` 通过、驱动截图核对、`cargo test --workspace` 通过后再提交（只 `git add` 自己的路径）。
