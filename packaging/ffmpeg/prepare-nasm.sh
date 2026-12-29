#!/bin/bash
# Intel 版 macOS 的测试和打包使用相同的 NASM 源码
set -euo pipefail

# shellcheck source=packaging/ffmpeg/download.sh
source "$(dirname "$0")/download.sh"
out="${1:?}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

version=3.01
archive="nasm-$version.tar.bz2"
sha256=7a7b1ff3b0eef3247862f2fbe4ca605ccef770545d7af7979eba84a9d045c0b1
download_verified "$archive" "$sha256" "https://distfiles.macports.org/nasm/$archive" \
  "https://www.nasm.us/pub/nasm/releasebuilds/$version/$archive"
tar -xjf "$archive"
cd "nasm-$version"
./configure
make -j"${CARGO_BUILD_JOBS:-$(sysctl -n hw.ncpu)}" nasm
./nasm -v
install -m 755 nasm "$out/nasm"
