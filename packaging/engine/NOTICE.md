# 专业剪辑与合成引擎的来源和许可

ShotPoet 的专业剪辑界面、预览、播放与导出使用 Concat 的源码编译而成。ShotPoet 是独立产品，与 Concat 项目没有隶属或背书关系。

## Concat

- 上游为 `https://github.com/jub0t/Concat`。源码基于 `v0.2.15`，同步至 `https://github.com/shotpoet/Concat/tree/09ec953ff2f3f3659065399c3db1dceb04acd150`，版权归 Jareer Abdullah 和 Concat 贡献者所有，采用 GNU AGPL 第 3 版或更高版本。ShotPoet 的许可证文件 `LICENSE` 包含 AGPL 第 3 版正文。
- ShotPoet 使用的修改版源码见 `https://github.com/shotpoet/Concat/tree/b40b9388897118421890bc6ce98bf9399b3a115d`。该版本于 2027 年 1 月 2 日修改，包含嵌入式窗口、宿主输入、主题和译名、工程与模板管理、剪辑工作区布局、在线素材、资源目录及导出进程。依赖版本见 `crates/engine/Cargo.toml` 和 `Cargo.lock`。
- 「Concat」名称与标识归 Jareer Abdullah 所有，此处仅用于说明来源。
- 第三方组件来源见上述源码的 `THIRD_PARTY_NOTICES.md`。随包分发的剪辑组件许可和署名见 `LICENSES-STUDIO.txt`。FFmpeg 的来源和构建配置见本安装包的 `NOTICE.md`。

## 界面、图形与语音组件

| 内容 | 来源 | 许可 |
| --- | --- | --- |
| Slint 及修改版 Skia 渲染器 | `https://github.com/slint-ui/slint`、Concat 的 `src/patches/i-slint-renderer-skia/` | GPL-3.0-only |
| Skia 与 rust-skia | `https://skia.googlesource.com/skia`、`https://github.com/rust-skia/rust-skia` | BSD-3-Clause、MIT |
| wgpu | `https://github.com/gfx-rs/wgpu`、Concat 的 `src/patches/wgpu-core/` 与 `src/patches/wgpu-hal/` | MIT 或 Apache-2.0 |
| whisper.cpp 与 ggml | `https://github.com/ggml-org/whisper.cpp`、Concat 的 `src/patches/whisper-rs-sys/` | MIT |
| Silero VAD 6.2.0 | `https://huggingface.co/ggml-org/whisper-vad` | MIT |
| DeepFilterNet 3 | `https://github.com/Rikorose/DeepFilterNet` | MIT |
| Beat This! small | `https://github.com/CPJKU/beat_this` | MIT |
| 朗读录音样本 | `https://librivox.org`，Elizabeth Klett、Mark F. Smith、Ruth Golding、Bob Neufeld | 公有领域 |

## 随引擎编入的内容

| 内容 | 来源 | 许可 |
| --- | --- | --- |
| Bungee 音频变速 | `https://github.com/bungee-audio-stretch/bungee`，Copyright (C) 2020-2026 Parabola Research Limited | MPL-2.0 |
| Eigen | `https://gitlab.com/libeigen/eigen` | MPL-2.0 |
| PFFFT | `https://bitbucket.org/jpommier/pffft`，Copyright (c) 2013 Julien Pommier，Copyright (c) 2004 the University Corporation for Atmospheric Research | FFTPACK 许可 |
| MediaPipe Selfie Segmentation 模型 | `https://huggingface.co/onnx-community/mediapipe_selfie_segmentation` | Apache-2.0 |
| MediaPipe BlazeFace (Full Range) 模型 | `https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range`，由 Concat 转换为 ONNX | Apache-2.0 |
| 效果缩略图的示意照片 | Sou Jest，`https://unsplash.com/photos/2v921tlqdXE` | Unsplash 许可 |
| 文字字体 | Concat 源码的 `src/crates/concat-text/fonts/`，各字体的许可正文在同目录 | SIL OFL 1.1 或 Apache-2.0 |

Bungee、Eigen 与 PFFFT 的源码和许可正文在 Concat 源码的 `src/crates/concat-stretch/third_party/`。

## 使用时下载的模型

以下模型按需下载。普通剪辑台使用缓存目录的 `engine/`，专业剪辑使用用户数据目录的 `studio/`。

| 模型 | 来源 | 许可 |
| --- | --- | --- |
| Robust Video Matting（MobileNetV3），用于人物 | `https://github.com/PeterL1n/RobustVideoMatting` | GPL-3.0 |
| IS-Net，用于物体 | `https://github.com/xuebinqin/DIS`，ONNX 版本来自 `https://github.com/danielgatis/rembg` | Apache-2.0 |
| SlimSAM，用于画笔抠像 | `https://huggingface.co/Xenova/slimsam-77-uniform` | Apache-2.0 |
| Whisper，用于转写 | `https://huggingface.co/ggerganov/whisper.cpp` | MIT |
| NVIDIA Parakeet TDT 0.6B v3，用于转写 | `https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3`，k2-fsa 发布的 int8 ONNX 版本 | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| Kokoro-82M，用于配音 | `https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX` | Apache-2.0 |
| Chatterbox Turbo，用于配音 | `https://huggingface.co/ResembleAI/chatterbox-turbo-ONNX` | MIT |
| Kyutai Pocket TTS，用于配音 | `https://huggingface.co/KevinAHM/pocket-tts-onnx` | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |

## 使用时下载的字体

专业剪辑的文字样式使用以下字体，按需下载到用户数据目录的 `studio/`。均采用 SIL OFL 1.1，由 `packaging/library/fonts.py` 裁剪并改名，版权与许可写入字体的名称表。

| 字体 | 来源 |
| --- | --- |
| 思源黑体 Bold、Heavy | `https://github.com/adobe-fonts/source-han-sans` |
| 思源宋体 SemiBold、Heavy | `https://github.com/adobe-fonts/source-han-serif` |
| 站酷快乐体 | `https://github.com/google/fonts/tree/main/ofl/zcoolkuaile` |
| 站酷庆科黄油体 | `https://github.com/google/fonts/tree/main/ofl/zcoolqingkehuangyou` |
| 得意黑 | `https://github.com/atelier-anchor/smiley-sans` |
| 霞鹜文楷 Medium | `https://github.com/lxgw/LxgwWenKai` |
| 马善政毛笔楷书 | `https://github.com/google/fonts/tree/main/ofl/mashanzheng` |
| 钟齐志莽行书 | `https://github.com/google/fonts/tree/main/ofl/zhimangxing` |
| 龙藏体 | `https://github.com/google/fonts/tree/main/ofl/longcang` |
| 抖音美好体 | `https://github.com/bytedance/fonts` |
| 铁蒺藜体 | `https://github.com/Buernia/Tiejili` |
| 童趣体 | `https://github.com/Des-Magmeta/ChildFunSans` |
| 霞鹜漫黑 | `https://github.com/lxgw/LxgwMarkerGothic` |
| 朱雀仿宋 | `https://github.com/TrionesType/zhuque` |
| 香萃刻宋 | `https://github.com/Miiiller/Xiangcui-Kesong` |
| 道源符体 | `https://github.com/Losketch/daoist-sigi-source` |
| 975 圆体 | `https://github.com/lxgw/975Yuan` |
| 小赖字体 | `https://github.com/lxgw/kose-font` |
| 缝合像素 12px | `https://github.com/TakWolf/fusion-pixel-font` |

## ONNX Runtime

视觉与语音模型使用微软的 ONNX Runtime（`https://github.com/microsoft/onnxruntime`，MIT，Copyright (c) Microsoft Corporation）。Windows、Linux 与 Intel Mac 安装包带有微软发布的动态库，未经修改，许可与第三方声明见同目录的 `LICENSE-ONNXRUNTIME.txt` 和 `NOTICES-ONNXRUNTIME.txt`。Apple 芯片版本静态链接 `https://github.com/pykeio/ort` 提供的构建。

## Microsoft Visual C++ 运行库

Windows 安装包带有 `msvcp140*.dll` 与 `vcruntime140*.dll`，取自 Visual Studio 的可再发行目录，未经修改，按微软的 Visual Studio 许可条款分发。
