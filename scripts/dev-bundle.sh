#!/bin/bash
# 把调试构建打成最小的 macOS 应用包，用于让系统把 shotpoet:// 深链接交给客户端；用法：scripts/dev-bundle.sh [debug|release]
set -euo pipefail

profile="${1:-debug}"
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/target/dev/ShotPoet.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$root/target/$profile/shotpoet" "$app/Contents/MacOS/shotpoet"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>ai.shotpoet.desktop.dev</string>
  <key>CFBundleName</key><string>ShotPoet</string>
  <key>CFBundleExecutable</key><string>shotpoet</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.7.0</string>
  <key>NSMicrophoneUsageDescription</key><string>Record voiceovers for the editing timeline.</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>ShotPoet</string>
    <key>CFBundleURLSchemes</key><array><string>shotpoet</string></array>
  </dict></array>
</dict>
</plist>
PLIST

codesign --force --sign - "$app" >/dev/null 2>&1
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app"
echo "$app"
