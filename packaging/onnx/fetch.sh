#!/bin/bash
# 从微软的 NuGet 包取出某个平台的 ONNX Runtime 动态库，放到 packaging/onnx/out/<目标>/lib/，最后一行输出产物目录
# 目标：macos-x64、windows-x64、linux-x64、linux-arm64
# Windows 与 Linux 编译客户端时设 `ORT_LIB_LOCATION=<产物>/lib` 与 `ORT_PREFER_DYNAMIC_LINK=1`
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
source "$here/versions.env"
# shellcheck source=packaging/ffmpeg/download.sh
source "$here/../ffmpeg/download.sh"

target="${1:?用法：fetch.sh <macos-x64|windows-x64|linux-x64|linux-arm64>}"
version="$ONNX_VERSION"
sha256="$ONNX_SHA256"
case "$target" in
  macos-x64) rid=osx-x64; version="$ONNX_INTEL_MAC_VERSION"; sha256="$ONNX_INTEL_MAC_SHA256" ;;
  windows-x64) rid=win-x64 ;;
  linux-x64) rid=linux-x64 ;;
  linux-arm64) rid=linux-arm64 ;;
  *) echo "未知目标：$target" >&2; exit 1 ;;
esac

out="$here/out/$target"
if [[ -f "$out/.ready" && "$(cat "$out/.ready")" == "$version" ]]; then
  echo "$out"
  exit 0
fi

cache="$here/out/cache"
mkdir -p "$cache"
rm -rf "$out"
mkdir -p "$out/lib"

package="$cache/onnxruntime-$version.nupkg"
name=microsoft.ml.onnxruntime
download_verified "$package" "$sha256" "https://api.nuget.org/v3-flatcontainer/$name/$version/$name.$version.nupkg"

unpack="$(mktemp -d)"
trap 'rm -rf "$unpack"' EXIT
if command -v unzip >/dev/null; then
  unzip -q "$package" "runtimes/$rid/native/*" LICENSE ThirdPartyNotices.txt -d "$unpack"
else
  # Windows 自带的 `bsdtar` 支持解压 `ZIP`
  "${SYSTEMROOT:-C:/Windows}/System32/tar.exe" -xf "$package" -C "$unpack"
fi

native="$unpack/runtimes/$rid/native"
case "$target" in
  macos-x64) cp "$native/libonnxruntime.dylib" "$out/lib/" ;;
  windows-x64) cp "$native/onnxruntime.dll" "$native/onnxruntime.lib" "$out/lib/" ;;
  linux-*)
    install -m 755 "$native/libonnxruntime.so" "$out/lib/libonnxruntime.so.1"
    ln -s libonnxruntime.so.1 "$out/lib/libonnxruntime.so"
    ;;
esac
cp "$unpack/LICENSE" "$out/LICENSE-ONNXRUNTIME.txt"
cp "$unpack/ThirdPartyNotices.txt" "$out/NOTICES-ONNXRUNTIME.txt"

echo "$version" > "$out/.ready"
echo "$out"
