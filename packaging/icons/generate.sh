#!/bin/bash
# 从 icon.svg 生成各平台图标：png/<尺寸>.png（Linux 与窗口图标）、ShotPoet.icns（macOS）、shotpoet.ico（Windows）；需要 rsvg-convert、ImageMagick，.icns 还需要 macOS 的 iconutil
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cd "$here"
mkdir -p png

for size in 16 24 32 48 64 128 256 512 1024; do
  rsvg-convert -w "$size" -h "$size" icon.svg -o "png/${size}x${size}.png"
done

magick png/16x16.png png/24x24.png png/32x32.png png/48x48.png png/64x64.png png/128x128.png png/256x256.png shotpoet.ico

if command -v iconutil >/dev/null; then
  set_dir="$(mktemp -d)/ShotPoet.iconset"
  mkdir -p "$set_dir"
  for size in 16 32 128 256 512; do
    cp "png/${size}x${size}.png" "$set_dir/icon_${size}x${size}.png"
    cp "png/$((size * 2))x$((size * 2)).png" "$set_dir/icon_${size}x${size}@2x.png"
  done
  iconutil -c icns "$set_dir" -o ShotPoet.icns
  rm -rf "$(dirname "$set_dir")"
else
  echo 'iconutil 不可用，跳过 ShotPoet.icns' >&2
fi
