#!/bin/bash
# 生成 Linux 发行包：ShotPoet-<版本>[-arm64].AppImage 与 shotpoet_<版本>_<amd64|arm64>.deb（x64 的 AppImage 文件名不带架构，与更新检查的识别规则一致）。
# 用法：packaging/linux/build.sh [--arch x64|arm64]（默认取本机架构，需要在对应架构的机器上构建）；产物在 packaging/dist/linux-<架构>/。
# 安装目录布局（deb 装在 /opt/ShotPoet，AppImage 内为 usr/）：bin/{shotpoet,ffmpeg,ffprobe}、lib/*.so*，可执行文件的 rpath 为 $ORIGIN/../lib。
# 环境变量：SKIP_BUILD=1 复用已有的 release 构建；FFMPEG_DIR 指定 ffmpeg 目录（默认 packaging/ffmpeg/out/linux-<架构>，不存在时调用 fetch.sh 准备）；
#           `APPIMAGETOOL` 指定 `appimagetool` 的路径（默认从 GitHub 下载到 `packaging/dist/cache`）
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
arch="$(uname -m)"
case "$arch" in x86_64) arch=x64 ;; aarch64) arch=arm64 ;; esac
while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch) arch="$2"; shift 2 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

case "$arch" in
  x64) deb_arch=amd64; image_suffix=; tool_arch=x86_64 ;;
  arm64) deb_arch=arm64; image_suffix=-arm64; tool_arch=aarch64 ;;
  *) echo "不支持的架构：$arch" >&2; exit 2 ;;
esac
[[ "$(uname -m)" == "$tool_arch" ]] || { echo "需要在 $tool_arch 机器上构建 $arch 的包" >&2; exit 1; }

version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *.\(.*\).$/\1/p;}' "$root/Cargo.toml")"
[[ -n "$version" ]] || { echo "读不到版本号" >&2; exit 1; }

dist="$root/packaging/dist/linux-$arch"
cache="$root/packaging/dist/cache"
ffmpeg_dir="${FFMPEG_DIR:-$root/packaging/ffmpeg/out/linux-$arch}"
if [[ ! -x "$ffmpeg_dir/bin/ffmpeg" ]]; then
  "$root/packaging/ffmpeg/fetch.sh" "linux-$arch" >/dev/null
fi

onnx_dir="$("$root/packaging/onnx/fetch.sh" "linux-$arch" | tail -n 1)"

if [[ -z "${SKIP_BUILD:-}" ]]; then
  # `ort-sys` 把动态库链接到这两个目录，目录须先存在
  mkdir -p "$root"/target/release/build/{examples,deps}
  (cd "$root" && ORT_LIB_LOCATION="$onnx_dir/lib" ORT_PREFER_DYNAMIC_LINK=1 PKG_CONFIG_PATH="$ffmpeg_dir/lib/pkgconfig" RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,--disable-new-dtags,-rpath,\$ORIGIN/../lib" cargo build --release --locked -p shotpoet)
fi

rm -rf "$dist"
mkdir -p "$dist" "$cache"

# 把应用文件放进 <前缀>/{bin,lib,licenses}
install_tree() {
  local prefix="$1"
  mkdir -p "$prefix/bin" "$prefix/lib" "$prefix/licenses"
  install -m 755 "$root/target/release/shotpoet" "$prefix/bin/shotpoet"
  install -m 755 "$ffmpeg_dir/bin/ffmpeg" "$ffmpeg_dir/bin/ffprobe" "$prefix/bin/"
  cp -a "$ffmpeg_dir"/lib/*.so* "$onnx_dir/lib/libonnxruntime.so.1" "$prefix/lib/"
  strip --strip-unneeded "$prefix/bin/shotpoet" "$prefix/bin/ffmpeg" "$prefix/bin/ffprobe" 2>/dev/null || true
  cp "$root/LICENSE" "$root/packaging/ffmpeg/NOTICE.md" "$root/packaging/ffmpeg/LICENSE-LGPL-3.0.txt" "$onnx_dir"/*.txt "$prefix/licenses/"
  cp "$root/packaging/engine/NOTICE.md" "$prefix/licenses/NOTICE-ENGINE.md"
  cp "$root/packaging/engine/LICENSES-STUDIO.txt" "$prefix/licenses/LICENSES-STUDIO.txt"
}

install_icons() {
  local share="$1" size
  for size in 16 32 48 64 128 256 512; do
    install -Dm 644 "$root/packaging/icons/png/${size}x${size}.png" "$share/icons/hicolor/${size}x${size}/apps/shotpoet.png"
  done
}

# ---- deb ----
deb_root="$dist/deb-root"
install_tree "$deb_root/opt/ShotPoet"
mkdir -p "$deb_root/usr/bin" "$deb_root/usr/share/applications" "$deb_root/usr/share/doc/shotpoet" "$deb_root/DEBIAN"
ln -s /opt/ShotPoet/bin/shotpoet "$deb_root/usr/bin/shotpoet"
install -m 644 "$root/packaging/linux/shotpoet.desktop" "$deb_root/usr/share/applications/shotpoet.desktop"
install_icons "$deb_root/usr/share"
cat "$root/LICENSE" "$root/packaging/ffmpeg/NOTICE.md" "$root/packaging/engine/NOTICE.md" > "$deb_root/usr/share/doc/shotpoet/copyright"

installed_size="$(du -sk "$deb_root" | cut -f1)"
cat > "$deb_root/DEBIAN/control" <<CONTROL
Package: shotpoet
Version: $version
Architecture: $deb_arch
Maintainer: ShotPoet <support@shotpoet.ai>
Section: video
Priority: optional
Installed-Size: $installed_size
Depends: libc6, libasound2t64 | libasound2, libdbus-1-3, libfontconfig1, libfreetype6, libvulkan1, libwayland-client0, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libxcb1, xdg-utils, policykit-1 | pkexec
Homepage: https://shotpoet.ai
Description: ShotPoet desktop client
 Generate images and videos, edit storyboards and export films on your own computer.
CONTROL
dpkg-deb --root-owner-group --build "$deb_root" "$dist/shotpoet_${version}_${deb_arch}.deb" >/dev/null
rm -rf "$deb_root"

# ---- AppImage ----
app_dir="$dist/AppDir"
install_tree "$app_dir/usr"
install_icons "$app_dir/usr/share"
install -Dm 644 "$root/packaging/linux/shotpoet.desktop" "$app_dir/shotpoet.desktop"
install -m 644 "$root/packaging/icons/png/256x256.png" "$app_dir/shotpoet.png"
ln -s shotpoet.png "$app_dir/.DirIcon"
cat > "$app_dir/AppRun" <<'APPRUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
exec "$here/usr/bin/shotpoet" "$@"
APPRUN
chmod 755 "$app_dir/AppRun"

tool="${APPIMAGETOOL:-$cache/appimagetool-$tool_arch.AppImage}"
if [[ ! -x "$tool" ]]; then
  curl -fsSL --retry 3 -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$tool_arch.AppImage"
  chmod +x "$tool"
fi

# --appimage-extract-and-run：构建机没有 FUSE 时也能运行 appimagetool
ARCH="$tool_arch" "$tool" --appimage-extract-and-run --no-appstream "$app_dir" "$dist/ShotPoet-$version$image_suffix.AppImage" >/dev/null
rm -rf "$app_dir"

echo "$dist"
ls -1 "$dist"
