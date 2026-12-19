#!/bin/bash
# 以界面驱动模式在后台启动调试构建（不抢焦点）：scripts/run-driven.sh [环境变量=值 ...]
# 之后用 scripts/drive.py /tmp/shotpoet-driver.sock '命令' ... 驱动；结束时 pkill -f target/debug/shotpoet
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
sock=/tmp/shotpoet-driver.sock
rm -f "$sock"
cd "$root"
cargo build -p shotpoet --features driver 2>&1 | grep -E '^(error|warning: unused)' -A6 || true
env GPUI_KIT_DRIVER="socket:$sock" GPUI_KIT_DRIVER_SIZE=1280x800 "$@" nohup "$root/target/debug/shotpoet" >/tmp/shotpoet-driven.log 2>&1 &
echo "pid $!"
