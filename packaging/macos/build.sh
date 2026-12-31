#!/bin/bash
# 生成 macOS 发行包：ShotPoet.app、ShotPoet-<版本>[-arm64].dmg 与 ShotPoet-<版本>[-arm64]-mac.zip（x64 的文件名不带架构，与更新检查的识别规则一致）
# 用法：packaging/macos/build.sh [--arch arm64|x64]（默认取本机架构）；产物在 packaging/dist/macos-<架构>/
# 签名与公证（环境变量）：
#   CODESIGN_IDENTITY   签名身份，如 `Developer ID Application: …`；未设置或为 - 时做 ad-hoc 签名（不启用 hardened runtime，不公证）
#   公证（仅在真实身份下执行）：NOTARY_PROFILE（notarytool 的钥匙串配置名），或 APPLE_ID + APPLE_TEAM_ID + APPLE_APP_PASSWORD
# 其他：SKIP_BUILD=1 复用已有的 release 构建；FFMPEG_DIR 指定 ffmpeg 目录（默认 packaging/ffmpeg/out/macos-<架构>，不存在时调用 fetch.sh 准备）
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
arch="$(uname -m)"
[[ "$arch" == x86_64 ]] && arch=x64
while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch) arch="$2"; shift 2 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

case "$arch" in
  arm64) triple=aarch64-apple-darwin; machine=arm64; suffix=-arm64 ;;
  x64) triple=x86_64-apple-darwin; machine=x86_64; suffix= ;;
  *) echo "不支持的架构：$arch" >&2; exit 2 ;;
esac

version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *.\(.*\).$/\1/p;}' "$root/Cargo.toml")"
[[ -n "$version" ]] || { echo "读不到版本号" >&2; exit 1; }

identity="${CODESIGN_IDENTITY:--}"
dist="$root/packaging/dist/macos-$arch"
app="$dist/ShotPoet.app"
macos="$app/Contents/MacOS"
frameworks="$app/Contents/Frameworks"

MACOSX_DEPLOYMENT_TARGET="$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$root/packaging/macos/Info.plist.in")"
export MACOSX_DEPLOYMENT_TARGET
if [[ -z "${FFMPEG_DIR:-}" ]]; then
  "$root/packaging/ffmpeg/fetch.sh" "macos-$arch" >&2
fi
ffmpeg_dir="${FFMPEG_DIR:-$root/packaging/ffmpeg/out/macos-$arch}"

if [[ -z "${SKIP_BUILD:-}" ]]; then
  (cd "$root" && FFMPEG_DIR="$ffmpeg_dir" cargo build --release --locked -p shotpoet --target "$triple")
fi

rm -rf "$dist"
mkdir -p "$macos" "$frameworks" "$app/Contents/Resources"
cp "$root/target/$triple/release/shotpoet" "$macos/shotpoet"
cp "$ffmpeg_dir/bin/ffmpeg" "$ffmpeg_dir/bin/ffprobe" "$macos/"
cp "$root/packaging/icons/ShotPoet.icns" "$app/Contents/Resources/ShotPoet.icns"
sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist.in" > "$app/Contents/Info.plist"
mkdir -p "$app/Contents/Resources/licenses"
cp "$root/LICENSE" "$root/packaging/ffmpeg/NOTICE.md" "$root/packaging/ffmpeg/LICENSE-LGPL-3.0.txt" "$app/Contents/Resources/licenses/"
cp "$root/packaging/engine/NOTICE.md" "$app/Contents/Resources/licenses/NOTICE-ENGINE.md"
cp "$root/packaging/engine/LICENSES-STUDIO.txt" "$app/Contents/Resources/licenses/LICENSES-STUDIO.txt"

# Intel 芯片的 ONNX Runtime 在首次使用时从 Frameworks 加载，Apple 芯片静态链接
if [[ "$arch" == x64 ]]; then
  onnx_dir="$("$root/packaging/onnx/fetch.sh" macos-x64 | tail -n 1)"
  cp "$onnx_dir/lib/libonnxruntime.dylib" "$frameworks/"
  cp "$onnx_dir"/*.txt "$app/Contents/Resources/licenses/"
fi

# 收集非系统的动态库：递归读取依赖，复制到 Frameworks，并把引用改成 @rpath
collect() {
  local binary="$1" dependency name
  while IFS= read -r dependency; do
    case "$dependency" in
      /usr/lib/*|/System/*|@executable_path/*|@loader_path/*) continue ;;
    esac
    name="$(basename "$dependency")"
    if [[ ! -f "$frameworks/$name" ]]; then
      local source="$dependency"
      if [[ "$dependency" == @rpath/* ]]; then
        source="$ffmpeg_dir/lib/$name"
      fi
      [[ -f "$source" ]] || { echo "找不到依赖库：$dependency" >&2; exit 1; }
      cp "$source" "$frameworks/$name"
      chmod 644 "$frameworks/$name"
      install_name_tool -id "@rpath/$name" "$frameworks/$name"
      collect "$frameworks/$name"
    fi
    install_name_tool -change "$dependency" "@rpath/$name" "$binary"
  done < <(otool -L "$binary" | tail -n +2 | awk '{print $1}')
}

for binary in "$macos/shotpoet" "$macos/ffmpeg" "$macos/ffprobe"; do
  collect "$binary"
  # 已有的 rpath 指向构建机目录，换成包内的 Frameworks
  while IFS= read -r path; do
    install_name_tool -delete_rpath "$path" "$binary" 2>/dev/null || true
  done < <(otool -l "$binary" | awk '/cmd LC_RPATH/{f=1} f&&/path /{print $2; f=0}')
  install_name_tool -add_rpath @executable_path/../Frameworks "$binary"
done

# 主程序、媒体工具和所有动态库必须符合应用声明的架构和最低系统版本
for binary in "$macos"/* "$frameworks"/*.dylib; do
  lipo "$binary" -verify_arch "$machine"
  minimum="$(otool -l "$binary" | awk '/cmd LC_VERSION_MIN_MACOSX/ {old=1} old && $1=="version" {print $2; old=0} $1=="minos" {print $2}')"
  if [[ -z "$minimum" || "$(printf '%s\n' "$minimum" "$MACOSX_DEPLOYMENT_TARGET" | sort -V | tail -n 1)" != "$MACOSX_DEPLOYMENT_TARGET" ]]; then
    echo "$binary 的最低系统版本为 $minimum，应用声明为 $MACOSX_DEPLOYMENT_TARGET" >&2
    exit 1
  fi
done

# 签名：由内向外，先动态库与辅助可执行文件，最后应用包
options=()
if [[ "$identity" != - ]]; then
  options=(--options runtime --timestamp)
fi
sign() { codesign --force --sign "$identity" ${options[@]+"${options[@]}"} "$@"; }

for library in "$frameworks"/*.dylib; do sign "$library"; done
sign "$macos/ffmpeg"
sign "$macos/ffprobe"
sign --entitlements "$root/packaging/macos/entitlements.plist" "$app"
codesign --verify --deep --strict "$app"

notarize() { # 文件
  if [[ -n "${NOTARY_PROFILE:-}" ]]; then
    xcrun notarytool submit "$1" --keychain-profile "$NOTARY_PROFILE" --wait
  else
    xcrun notarytool submit "$1" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD" --wait
  fi
}

can_notarize=
if [[ "$identity" != - && ( -n "${NOTARY_PROFILE:-}" || ( -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ) ) ]]; then
  can_notarize=1
fi

if [[ -n "$can_notarize" ]]; then
  ditto -c -k --keepParent "$app" "$dist/notarize.zip"
  notarize "$dist/notarize.zip"
  rm -f "$dist/notarize.zip"
  xcrun stapler staple "$app"
fi

zip="$dist/ShotPoet-$version$suffix-mac.zip"
dmg="$dist/ShotPoet-$version$suffix.dmg"

ditto -c -k --keepParent "$app" "$zip"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
hdiutil create -volname ShotPoet -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null
[[ "$identity" == - ]] || codesign --force --sign "$identity" --timestamp "$dmg"

if [[ -n "$can_notarize" ]]; then
  notarize "$dmg"
  xcrun stapler staple "$dmg"
fi

echo "$dist"
ls -1 "$dist"
