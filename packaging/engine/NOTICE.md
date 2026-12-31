# 合成引擎的来源与许可

ShotPoet 的剪辑预览、播放与导出使用 Concat 的引擎源码编译而成。ShotPoet 是独立产品，与 Concat 项目没有隶属或背书关系。

## Concat

- 来源：`https://github.com/jub0t/Concat`，引用的版本标签与提交见 `crates/engine/Cargo.toml` 和 `Cargo.lock`，源码未经修改。
- 许可：GNU AGPL v3 或更高版本，与 ShotPoet 的 `LICENSE` 为同一份许可正文。
- 「Concat」名称与标识归 Jareer Abdullah 所有，此处仅用于说明来源。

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

抠像首次使用时从 Concat 的 GitHub Releases 下载模型，存入缓存目录的 `engine/cutout-models/`，不随安装包分发。

| 模型 | 来源 | 许可 |
| --- | --- | --- |
| Robust Video Matting（MobileNetV3），用于人物 | `https://github.com/PeterL1n/RobustVideoMatting` | GPL-3.0 |
| IS-Net，用于物体 | `https://github.com/xuebinqin/DIS`，ONNX 版本来自 `https://github.com/danielgatis/rembg` | Apache-2.0 |

## ONNX Runtime

人像识别使用微软的 ONNX Runtime（`https://github.com/microsoft/onnxruntime`，MIT，Copyright (c) Microsoft Corporation）。Windows、Linux 与 Intel Mac 安装包带有微软发布的动态库，未经修改，许可与第三方声明见同目录的 `LICENSE-ONNXRUNTIME.txt` 和 `NOTICES-ONNXRUNTIME.txt`。Apple 芯片版本静态链接 `https://github.com/pykeio/ort` 提供的构建。

## Microsoft Visual C++ 运行库

Windows 安装包带有 `msvcp140*.dll` 与 `vcruntime140*.dll`，取自 Visual Studio 的可再发行目录，未经修改，按微软的 Visual Studio 许可条款分发。
