#!/bin/bash
# 准备某个平台的 LGPL ffmpeg（共享库、可执行文件与头文件），放到 packaging/ffmpeg/out/<目标>/。
# 目标：macos-arm64、macos-x64、windows-x64、linux-x64、linux-arm64。
# 产物布局：bin/（ffmpeg、ffprobe，Windows 另含 DLL）、lib/（共享库，Linux 与 macOS 含 pkgconfig/）、include/、LICENSE-FFMPEG.txt。
# macOS 使用官方源码构建，其余平台使用 BtbN 的预编译构建，均校验 SHA-256
# 构建客户端时，macOS 与 Linux 设 `PKG_CONFIG_PATH=<产物>/lib/pkgconfig`，Windows 设 `FFMPEG_DIR=<产物>`
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$here/versions.env"
# shellcheck source=packaging/ffmpeg/download.sh
source "$here/download.sh"

target="${1:?用法：fetch.sh <macos-arm64|macos-x64|windows-x64|linux-x64|linux-arm64>}"
out="$here/out/$target"
stamp="$out/.ready"
identity="$FFMPEG_VERSION $BTBN_TAG"

if [[ -f "$stamp" && "$(cat "$stamp")" == "$identity" ]]; then
  echo "$out"
  exit 0
fi

cache="$here/out/cache"
mkdir -p "$cache"
rm -rf "$out"
mkdir -p "$out"

btbn() { # 平台名 校验和 扩展名
  local name="ffmpeg-$BTBN_BUILD-$1-lgpl-shared-$BTBN_SERIES.$3"
  download_verified "$cache/$name" "$2" "https://github.com/$BTBN_REPO/releases/download/$BTBN_TAG/$name"
  local unpack
  unpack="$(mktemp -d)"
  if [[ "$3" != zip ]]; then
    tar -xJf "$cache/$name" -C "$unpack"
  elif command -v unzip >/dev/null; then
    unzip -q "$cache/$name" -d "$unpack"
  else
    # Windows 自带的 `bsdtar` 支持解压 `ZIP`
    local bsdtar="${SYSTEMROOT:-C:/Windows}/System32/tar.exe"
    [[ -x "$bsdtar" ]] || bsdtar=tar
    "$bsdtar" -xf "$cache/$name" -C "$unpack"
  fi
  cp -R "$unpack"/ffmpeg-*/bin "$unpack"/ffmpeg-*/lib "$unpack"/ffmpeg-*/include "$out/"
  cp "$unpack"/ffmpeg-*/LICENSE.txt "$out/LICENSE-FFMPEG.txt"
  rm -f "$out"/bin/ffplay "$out"/bin/ffplay.exe
  rm -rf "$unpack"
}

case "$target" in
  macos-arm64|macos-x64)
    expected=$([[ "$target" == macos-arm64 ]] && echo arm64 || echo x86_64)
    [[ "$(uname -s)" == Darwin && "$(uname -m)" == "$expected" ]] || { echo "$target 需要在对应架构的 macOS 上构建" >&2; exit 1; }
    download_ffmpeg_source "$cache/ffmpeg-$FFMPEG_VERSION.tar.xz"
    "$here/build-macos.sh" "$out" "$cache/ffmpeg-$FFMPEG_VERSION.tar.xz"
    cp "$here/LICENSE-LGPL-3.0.txt" "$out/LICENSE-FFMPEG.txt" 2>/dev/null || true
    ;;
  linux-x64) btbn linux64 "$BTBN_SHA256_LINUX_X64" tar.xz ;;
  linux-arm64) btbn linuxarm64 "$BTBN_SHA256_LINUX_ARM64" tar.xz ;;
  windows-x64) btbn win64 "$BTBN_SHA256_WINDOWS_X64" zip ;;
  *) echo "未知目标：$target" >&2; exit 1 ;;
esac

echo "$identity" > "$stamp"
echo "$out"
