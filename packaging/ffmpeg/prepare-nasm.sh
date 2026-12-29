#!/bin/bash
# Intel 版 macOS 的测试和打包使用相同的 NASM 源码
set -euo pipefail

out="${1:?}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

version=3.01
archive="nasm-$version.tar.bz2"
sha256=7a7b1ff3b0eef3247862f2fbe4ca605ccef770545d7af7979eba84a9d045c0b1
for base in https://distfiles.macports.org/nasm "https://www.nasm.us/pub/nasm/releasebuilds/$version"; do
  if curl -fsSL --retry 2 --connect-timeout 10 --max-time 90 -o "$archive" "$base/$archive" &&
    echo "$sha256  $archive" | shasum -a 256 -c -; then
    tar -xjf "$archive"
    cd "nasm-$version"
    ./configure
    make -j"${CARGO_BUILD_JOBS:-$(sysctl -n hw.ncpu)}" nasm
    ./nasm -v
    install -m 755 nasm "$out/nasm"
    exit 0
  fi
done
echo "无法获取校验通过的 NASM $version 源码" >&2
exit 1
