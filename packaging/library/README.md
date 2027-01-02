# 在线素材

界面与制作要求见 `DESIGN.md` 的「在线素材」。标识均带 `shotpoet.` 前缀，名称与示例文字提供简体中文、繁体中文、英文、日文与西班牙文。

| 路径 | 内容 |
| --- | --- |
| `text/` | 文字样式，每个样式一个文件，含五种语言的名称、示例文字与字体 |
| `transitions/` | 转场，每个文件夹含清单、着色器与五种语言的名称 |
| `fonts.toml` | 字体的来源、校验值、许可与发布名称 |
| `fonts.py` | 裁剪字体并改名 |
| `presets.py` | 把文字样式按语言展开为编辑器的样式包 |
| `pack.py` | 渲染预览图，生成并签名供客户端下载的目录 |

## 制作与发布

字体原文件与裁剪后的字体不进入仓库。在仓库根目录运行：

```bash
python3 -I packaging/library/fonts.py <原文件目录> <字体目录>
python3 packaging/library/pack.py build <字体目录> <Concat 目录> <输出目录>
```

客户端从 `https://shotpoet.ai/studio-library/` 读取目录，用内置的根公钥核对签名。文件由站点的 nginx 从素材目录直接提供。字体、素材与预览图的文件名含校验值，长期缓存。`effects` 每次访问都核对更新。

发布须先经确认。先上传新文件，再上传 `effects`，不需要重启服务：

```bash
rsync -rt --chmod=D755,F644 --exclude /api/app/v1/library/effects <输出目录>/ <主机>:<素材目录>/
```

```bash
rsync -t --chmod=F644 <输出目录>/api/app/v1/library/effects <主机>:<素材目录>/api/app/v1/library/effects
```

旧文件保留在服务器上，供尚未更新目录的客户端下载。

签名密钥保存在 `~/.config/shotpoet/library`，由 `pack.py keys` 生成。根私钥用于签发工作密钥，工作密钥用于签署目录，两者都不进入仓库，须另行备份。

## 文字样式（53 个）

### 基础（7 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 醒目标题 | Headline | `headline` | 思源黑体 Heavy | 白字、柔和投影 | 上浮、淡出 | 山海之间 |
| 黑边白字 | Black Outline | `outlined` | 思源黑体 Bold | 白字、黑色描边 | 淡入淡出 | 今天也要加油 |
| 宋体标题 | Serif Title | `serif-title` | 思源宋体 SemiBold | 宋体、加宽字距 | 淡入淡出 | 长夜将明 |
| 主副标题 | Title and Subtitle | `title-pair` | 思源黑体 Heavy | 大标题加小号副标题 | 上浮、淡出 | 城市漫游 / 第三站 · 旧码头 |
| 厚重标题 | Heavy Title | `heavy-title` | 庞门正道标题体 | 粗重白字、柔和投影 | 落下、淡出 | 强势来袭 |
| 短视频标题 | Clip Title | `clip-title` | 抖音美好体 | 白字、黑色描边、红色错位投影 | 弹出、淡出 | 看到最后 |
| 圆润标题 | Soft Round | `soft-round` | 975 圆体 | 圆润白字、暖色投影 | 上浮、淡出 | 慢慢生活 |

### 短剧（10 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 集数 | Episode | `episode` | 思源宋体 Heavy | 金色集数加大号标题 | 淡入淡出 | 第 1 集 / 重逢 |
| 人物介绍 | Character Intro | `character` | 思源宋体 Heavy | 姓名加身份，左对齐 | 向右滑动、淡出 | 林晚 / 沈氏集团继承人 |
| 地点时间 | Place and Time | `place-time` | 思源黑体 Bold | 地点与时间两行，左对齐 | 淡入淡出 | 江城 · 外滩 / 晚上 9:40 |
| 内心独白 | Inner Voice | `inner-voice` | 霞鹜文楷 Medium | 楷体、淡蓝光晕 | 淡入淡出 | 他怎么会在这里…… |
| 旁白 | Narration | `narration` | 霞鹜文楷 Medium | 半透明黑色底板 | 淡入淡出 | 那场大雨之后 |
| 悬念 | Cliffhanger | `cliffhanger` | 得意黑 | 红字、白色与深红双描边 | 缩小、淡出 | 他到底是谁？ |
| 下集预告 | Next Episode | `next-episode` | 得意黑 | 红色斜边底板 | 向右滑动、向左滑动 | 下集预告 |
| 系统提示 | System Notice | `system-notice` | 思源黑体 Bold | 青色边框与光晕 | 弹出、淡出 | 叮！隐藏任务已开启 |
| 仿宋旁注 | Fangsong Note | `fangsong-note` | 朱雀仿宋 | 米白仿宋、柔和投影 | 淡入淡出 | 那年的信没有寄出 |
| 符咒 | Talisman | `talisman` | 道源符体 | 黄色符纸底板、红字 | 放大、淡出 | 此地不宜久留 |

### 综艺（10 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 爆笑黄字 | Punchline Yellow | `punch-yellow` | 站酷快乐体 | 黄字、黑白双描边 | 弹出 | 笑不活了 |
| 心动粉字 | Heartbeat Pink | `heart-pink` | 站酷快乐体 | 白字、粉色双描边 | 弹出、淡出 | 心动了心动了 |
| 震惊 | Shock | `shock` | 站酷庆科黄油体 | 黄红渐变、白与深红描边 | 挤压回弹、弹出 | 什么?! |
| 彩色跳字 | Rainbow Hop | `rainbow` | 站酷快乐体 | 每个字一种颜色 | 落下、弹出 | 周末快乐出发 |
| 蓝色贴纸字 | Blue Sticker | `sticker-blue` | 站酷庆科黄油体 | 蓝字、宽白边 | 弹出 | 这一局稳了 |
| 小声吐槽 | Side Note | `side-note` | 霞鹜文楷 Medium | 小字、浅色描边 | 淡入淡出 | （其实没听懂） |
| 重点词 | Keyword | `keyword` | 思源黑体 Heavy | 关键词放大并换色 | 放大、淡出 | 只要三步就搞定 |
| 热血 | Hot-Blooded | `hot-blood` | 铁蒺藜体 | 黄红渐变、黑白双描边 | 缩小、弹出 | 燃起来了 |
| 童趣 | Childlike | `childlike` | 童趣体 | 每个字一种颜色、白与棕双描边 | 落下、弹出 | 小熊去上学 |
| 像素游戏 | Pixel Game | `pixel-game` | 缝合像素 12px | 像素字、深蓝描边、红色错位投影 | 弹出、淡出 | 游戏开始 |

### 发光（5 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 霓虹粉 | Neon Pink | `neon-pink` | 思源黑体 Bold | 粉色光晕 | 淡入淡出 | 午夜电台 |
| 霓虹蓝 | Neon Blue | `neon-blue` | 思源黑体 Bold | 蓝色光晕 | 淡入淡出 | 深海频率 |
| 空心灯管 | Neon Tube | `neon-tube` | 站酷庆科黄油体 | 空心描边加橙色光晕 | 淡入淡出 | 营业中 |
| 暖灯 | Warm Lamp | `warm-lamp` | 思源宋体 SemiBold | 暖黄光晕 | 淡入淡出 | 等你回家 |
| 月光 | Moonlight | `moonlight` | 思源宋体 Heavy | 冷白光晕 | 上浮、淡出 | 白月光 |

### 渐变（4 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 落日 | Sunset | `sunset` | 思源黑体 Heavy | 黄、橙、紫三色渐变 | 淡入淡出 | 追着落日跑 |
| 鎏金 | Gilded | `gilded` | 思源宋体 Heavy | 金属质感的金色 | 放大、淡出 | 盛世长歌 |
| 银色金属 | Chrome | `chrome` | 思源黑体 Heavy | 金属质感的银色 | 淡入淡出 | 钢铁之心 |
| 冰蓝 | Ice Blue | `ice` | 思源黑体 Heavy | 白到蓝渐变、淡蓝光晕 | 淡入淡出 | 零下二十度 |

### 立体（4 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 红色立体 | Red Block | `block-red` | 站酷庆科黄油体 | 红字、深红厚度 | 落下、弹出 | 限时挑战 |
| 金色立体 | Gold Block | `block-gold` | 思源黑体 Heavy | 金色渐变、棕色厚度 | 缩小、淡出 | 冠军诞生 |
| 复古叠层 | Retro Layer | `retro-layer` | 思源宋体 Heavy | 米白字、橙色叠层 | 淡入淡出 | 老街南货店 |
| 糖果 | Candy | `candy` | 站酷快乐体 | 粉白渐变、桃红厚度 | 挤压回弹、弹出 | 甜甜的一天 |

### 底板（7 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 黑底白字 | Black Label | `label-black` | 思源黑体 Bold | 每行一块黑色底板 | 向右滑动、淡出 | 先说结论 / 这样做更省事 |
| 荧光笔 | Highlighter | `marker` | 思源黑体 Heavy | 文字下半部的色条 | 淡入淡出 | 这句话要记住 |
| 蓝色斜条 | Blue Slant | `slant-blue` | 得意黑 | 蓝色斜边底板 | 向右滑动 | 进度播报 |
| 白色标签 | White Tag | `tag-white` | 思源黑体 Heavy | 白色圆角底板、黑字 | 弹出 | 好物清单 |
| 细线边框 | Line Frame | `frame-line` | 思源宋体 SemiBold | 白色细线边框 | 淡入淡出 | 第二章 |
| 促销大字 | Big Sale | `price-hit` | 庞门正道标题体 | 黄字、红色底板、白色边框 | 挤压回弹、弹出 | 今日特价 |
| 热门话题 | Hot Topic | `hot-topic` | 抖音美好体 | 红色圆角底板 | 向右滑动、淡出 | #热门话题 |

### 书写（6 个）

| 名称 | 英文名 | 标识 | 字体 | 效果 | 进场、出场 | 示例文字 |
| --- | --- | --- | --- | --- | --- | --- |
| 毛笔 | Brush | `brush` | 马善政毛笔楷书 | 毛笔楷书 | 淡入淡出 | 江湖路远 |
| 手写日记 | Diary | `diary` | 龙藏体 | 手写小字 | 淡入淡出 | 今天的风很温柔 |
| 行书落款 | Cursive Sign-off | `credits` | 钟齐志莽行书 | 行书、加宽字距 | 淡入淡出 | 全剧终 |
| 马克笔字 | Marker Pen | `marker-pen` | 霞鹜漫黑 | 红字、宽白边 | 淡入淡出 | 划重点 |
| 刻本 | Woodblock | `woodblock` | 香萃刻宋 | 刻本宋体、棕色描边 | 淡入淡出 | 山海异闻录 |
| 便签 | Sticky Note | `sticky-note` | 小赖字体 | 浅黄便签底板、深色字 | 弹出、淡出 | 记得带伞呀 |

## 转场（26 个）

| 分类 | 名称 | 英文名 | 标识 | 效果 | 可调参数 |
| --- | --- | --- | --- | --- | --- |
| 遮罩 | 墨迹晕开 | Ink Bloom | `ink-bloom` | 墨迹从几处晕开，显出下一个画面 | 强度、柔和度 |
| 遮罩 | 撕纸 | Paper Tear | `paper-tear` | 画面从中间撕开，带白色毛边 | 方向、粗细 |
| 遮罩 | 笔刷 | Brush Stroke | `brush-stroke` | 几道笔触依次刷出下一个画面 | 方向、条数 |
| 遮罩 | 烟雾 | Smoke | `smoke` | 烟雾漫过画面后散开 | 颜色、柔和度 |
| 遮罩 | 碎玻璃 | Glass Shatter | `glass-shatter` | 画面裂成碎片后落下 | 大小 |
| 遮罩 | 风沙 | Sand Blow | `sand-blow` | 画面化为细粒随风吹散 | 方向 |
| 剧情 | 眨眼 | Blink | `blink` | 眼睛合上再睁开，由模糊变清晰 | 模糊 |
| 剧情 | 回忆 | Flashback | `flashback` | 画面泛白并出现水波，进入往事 | 强度 |
| 剧情 | 心跳 | Heartbeat | `heartbeat` | 画面随两次心跳缩放，第二次切换 | 强度、暗角 |
| 剧情 | 倒带 | Rewind | `rewind` | 画面快速上卷，带磁带条纹 | 速度、噪点 |
| 剧情 | 时间流逝 | Time Passing | `time-lapse` | 光影自左向右掠过，明暗变化一次 | 强度 |
| 漫画 | 速度线 | Speed Lines | `speed-lines` | 速度线冲向中心，闪白后散开 | 颜色、线条 |
| 漫画 | 网点 | Halftone Dots | `halftone` | 网点由小变大盖住画面 | 网点大小、方向 |
| 漫画 | 漫画分格 | Comic Panels | `comic-panels` | 画面分成斜格，逐格换成下一个画面 | 数量 |
| 漫画 | 重击 | Hard Hit | `impact` | 画面猛推、错位抖动一次后切换 | 强度 |
| 胶片 | 胶片烧穿 | Burn Hole | `burn-hole` | 胶片烧出破洞，边缘带火光 | 发光 |
| 胶片 | 走片 | Film Advance | `film-advance` | 画面带片孔边框向上走一格 | 方向 |
| 胶片 | 跳片 | Gate Jump | `gate-jump` | 画面上下错位跳动，带划痕与漏光 | 强度、漏光 |
| 光效 | 日光掠过 | Sun Sweep | `sun-sweep` | 一束暖光扫过画面 | 方向、暖度 |
| 光效 | 霓虹扫光 | Neon Scan | `neon-scan` | 双色光线扫过，边缘发亮 | 颜色、色调 |
| 故障 | 关电视 | CRT Off | `crt-off` | 画面缩成亮线与亮点后重新亮起 | 线条 |
| 故障 | 信号中断 | No Signal | `no-signal` | 雪花噪点与横向撕裂 | 噪点 |
| 缩放 | 急推 | Crash Zoom | `crash-zoom` | 快速推近并带径向模糊，在最近处切换 | 强度 |
| 缩放 | 移焦 | Rack Focus | `rack-focus` | 前一个画面虚化，下一个画面由虚变实 | 大小 |
| 界面 | 手机上滑 | Swipe Up | `swipe-up` | 像刷短视频一样上滑到下一个画面 | 半径 |
| 界面 | 卡片叠放 | Card Stack | `card-stack` | 前一个画面缩小后退，下一个画面盖上来 | 方向 |

## 字体（21 款）

均采用 SIL Open Font License 1.1，裁剪后使用新名称，版权与许可写入字体的名称表。

| 字体 | 发布名称 | 来源 | 大小 | 使用的样式 |
| --- | --- | --- | --- | --- |
| 思源黑体 Heavy | ShotPoet Sans Heavy | `https://github.com/adobe-fonts/source-han-sans` | 2.3 MB | 21 个 |
| 思源黑体 Bold | ShotPoet Sans Bold | `https://github.com/adobe-fonts/source-han-sans` | 2.3 MB | 6 个 |
| 思源宋体 Heavy | ShotPoet Serif Heavy | `https://github.com/adobe-fonts/source-han-serif` | 3.1 MB | 5 个 |
| 思源宋体 SemiBold | ShotPoet Serif SemiBold | `https://github.com/adobe-fonts/source-han-serif` | 3.1 MB | 3 个 |
| 站酷快乐体 | ShotPoet Happy | `https://github.com/google/fonts/tree/main/ofl/zcoolkuaile` | 1.4 MB | 4 个 |
| 站酷庆科黄油体 | ShotPoet Butter | `https://github.com/google/fonts/tree/main/ofl/zcoolqingkehuangyou` | 5.2 MB | 4 个 |
| 得意黑 | ShotPoet Slant | `https://github.com/atelier-anchor/smiley-sans/releases/tag/v2.0.1` | 2.0 MB | 3 个 |
| 霞鹜文楷 Medium | ShotPoet Kai | `https://github.com/lxgw/LxgwWenKai/releases/tag/v1.530` | 5.1 MB | 4 个 |
| 马善政毛笔楷书 | ShotPoet Brush | `https://github.com/google/fonts/tree/main/ofl/mashanzheng` | 5.8 MB | 1 个 |
| 钟齐志莽行书 | ShotPoet Running | `https://github.com/google/fonts/tree/main/ofl/zhimangxing` | 4.0 MB | 1 个 |
| 龙藏体 | ShotPoet Diary | `https://github.com/google/fonts/tree/main/ofl/longcang` | 5.1 MB | 1 个 |
| 抖音美好体 | ShotPoet Clip | `https://github.com/bytedance/fonts` | 1.8 MB | 2 个 |
| 铁蒺藜体 | ShotPoet Thorn | `https://github.com/Buernia/Tiejili/releases/tag/1.100` | 1.9 MB | 5 个 |
| 童趣体 | ShotPoet Child | `https://github.com/Des-Magmeta/ChildFunSans/releases/tag/v1.401` | 2.3 MB | 5 个 |
| 霞鹜漫黑 | ShotPoet Marker | `https://github.com/lxgw/LxgwMarkerGothic/releases/tag/v1.016` | 2.0 MB | 1 个 |
| 朱雀仿宋 | ShotPoet Fangsong | `https://github.com/TrionesType/zhuque/releases/tag/v0.212` | 6.7 MB | 1 个 |
| 香萃刻宋 | ShotPoet Woodblock | `https://github.com/Miiiller/Xiangcui-Kesong` | 6.0 MB | 3 个 |
| 道源符体 | ShotPoet Talisman | `https://github.com/Losketch/daoist-sigi-source/releases/tag/V1.000` | 7.4 MB | 1 个 |
| 975 圆体 | ShotPoet Round | `https://github.com/lxgw/975Yuan/releases/tag/26.07.26` | 4.5 MB | 1 个 |
| 小赖字体 | ShotPoet Note | `https://github.com/lxgw/kose-font/releases/tag/v3.126` | 4.5 MB | 2 个 |
| 缝合像素 12px | ShotPoet Pixel | `https://github.com/TakWolf/fusion-pixel-font/releases/tag/2026.11.10` | 1.4 MB | 1 个 |

### 未发布

| 字体 | 状态 | 使用的样式 |
| --- | --- | --- |
| 庞门正道标题体 | 官方写明可免费商用，没有写明能否随软件再次分发。取得许可前不进入仓库和发布目录，简体中文目录不含使用它的样式 | 厚重标题、促销大字 |
