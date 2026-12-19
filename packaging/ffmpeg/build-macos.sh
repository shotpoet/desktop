#!/bin/bash
# 在 macOS 上从源码构建 LGPL 的 ffmpeg 共享库与可执行文件：只用系统库与 VideoToolbox/AudioToolbox，不含 GPL 与 nonfree 组件。
# 用法：build-macos.sh <输出目录> <源码压缩包>；产物布局 bin/{ffmpeg,ffprobe}、lib/*.dylib（安装名为 @rpath/…）、lib/pkgconfig、include
set -euo pipefail

out="$1"
source_archive="$2"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

tar -xJf "$source_archive" -C "$work"
cd "$work"/ffmpeg-*

# --disable-autodetect 避免链接到 Homebrew 等处的第三方库；H.264 编码用 VideoToolbox，AAC 用 ffmpeg 自带编码器
./configure \
  --prefix="$out" \
  --enable-shared --disable-static \
  --disable-gpl --disable-nonfree --enable-version3 \
  --disable-autodetect --disable-debug --disable-doc --disable-ffplay \
  --enable-videotoolbox --enable-audiotoolbox \
  --enable-zlib --enable-bzlib \
  --install-name-dir='@rpath' \
  --extra-ldexeflags='-Wl,-rpath,@executable_path/../lib' \
  ${FFMPEG_EXTRA_CONFIGURE:-}

make -j"$(sysctl -n hw.ncpu)"
make install
