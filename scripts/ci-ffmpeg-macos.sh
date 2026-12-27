#!/bin/bash
# macOS 媒体测试在临时目录构建带 `libx264` 的 FFmpeg

set -euo pipefail

source packaging/ffmpeg/versions.env
out="${RUNNER_TEMP:?}/ffmpeg-test"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fetch_source() {
  curl -fsSL --retry 3 -o "$1" "$2"
  echo "$3  $1" | shasum -a 256 -c -
}

cd "$work"
jobs="${CARGO_BUILD_JOBS:-$(sysctl -n hw.ncpu)}"
if [[ "$(uname -m)" == x86_64 ]]; then
  fetch_source nasm.zip https://www.nasm.us/pub/nasm/releasebuilds/3.01/macosx/nasm-3.01-macosx.zip \
    400b797db8fc7cb7046db0dda996fbae779f388869db39896f82cfac0534e94c
  unzip -q nasm.zip nasm-3.01/nasm
  export PATH="$work/nasm-3.01:$PATH"
fi

x264=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
fetch_source x264.tar.gz "https://codeload.github.com/mirror/x264/tar.gz/$x264" \
  cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9
tar -xzf x264.tar.gz
(
  cd "x264-$x264"
  ./configure --prefix="$work/encoder" --enable-static --enable-pic --disable-cli --disable-opencl
  make -j"$jobs"
  make install
)

fetch_source ffmpeg.tar.xz "$FFMPEG_SOURCE_URL" "$FFMPEG_SOURCE_SHA256"
tar -xJf ffmpeg.tar.xz
cd "ffmpeg-$FFMPEG_VERSION"
export PKG_CONFIG_PATH="$work/encoder/lib/pkgconfig"
./configure --prefix="$out" --enable-shared --disable-static \
  --disable-debug --disable-doc --disable-ffplay --disable-autodetect \
  --enable-videotoolbox --enable-audiotoolbox --enable-zlib --enable-bzlib \
  --enable-version3 --enable-gpl --enable-libx264
make -j"$jobs"
make install
