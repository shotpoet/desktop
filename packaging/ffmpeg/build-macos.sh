#!/bin/bash
# 在 macOS 上从源码构建 LGPL 的 ffmpeg 共享库与可执行文件：只用系统库与 VideoToolbox/AudioToolbox，不含 GPL 与 nonfree 组件。
# 用法：`build-macos.sh <输出目录> <源码压缩包> [arm64|x86_64]`
set -euo pipefail

out="$1"
source_archive="$2"
arch="${3:-$(uname -m)}"
if [[ "$arch" == "$(uname -m)" ]]; then
  set --
elif [[ "$arch" == arm64 && "$(uname -m)" == x86_64 ]]; then
  # 仅目标工具链指定架构，构建时使用的工具仍在宿主机上运行
  set -- --enable-cross-compile --target-os=darwin --arch=aarch64 --host-cc=clang \
    "--cc=clang -target arm64-apple-macos${MACOSX_DEPLOYMENT_TARGET:?}" \
    "--cxx=clang++ -target arm64-apple-macos${MACOSX_DEPLOYMENT_TARGET}"
else
  echo "不支持从 $(uname -m) 构建 $arch" >&2
  exit 1
fi
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

tar -xJf "$source_archive" -C "$work"
cd "$work"/ffmpeg-*

if [[ -n "${FFMPEG_EXTRA_CONFIGURE:-}" ]]; then
  read -r -a extra <<< "$FFMPEG_EXTRA_CONFIGURE"
  set -- "$@" "${extra[@]}"
fi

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
  "$@"

make -j"$(sysctl -n hw.ncpu)"
make install
