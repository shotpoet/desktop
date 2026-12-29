#!/bin/bash
# macOS 媒体测试在临时目录构建带 `libx264` 的 FFmpeg

set -euo pipefail

source packaging/ffmpeg/versions.env
source packaging/ffmpeg/download.sh
out="${RUNNER_TEMP:?}/ffmpeg-test"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

if [[ "$(uname -m)" == x86_64 ]]; then
  packaging/ffmpeg/prepare-nasm.sh "$work/asm"
  export PATH="$work/asm:$PATH"
fi

cd "$work"
jobs="${CARGO_BUILD_JOBS:-$(sysctl -n hw.ncpu)}"
x264=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
download_verified x264.tar.gz cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9 \
  "https://codeload.github.com/mirror/x264/tar.gz/$x264"
tar -xzf x264.tar.gz
(
  cd "x264-$x264"
  ./configure --prefix="$work/encoder" --enable-static --enable-pic --disable-cli --disable-opencl
  make -j"$jobs"
  make install
)

download_ffmpeg_source ffmpeg.tar.xz
tar -xJf ffmpeg.tar.xz
cd "ffmpeg-$FFMPEG_VERSION"
export PKG_CONFIG_PATH="$work/encoder/lib/pkgconfig"
./configure --prefix="$out" --enable-shared --disable-static \
  --disable-debug --disable-doc --disable-ffplay --disable-autodetect \
  --enable-videotoolbox --enable-audiotoolbox --enable-zlib --enable-bzlib \
  --enable-version3 --enable-gpl --enable-libx264
make -j"$jobs"
make install
