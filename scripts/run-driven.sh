#!/bin/bash
# 以界面驱动模式在后台启动调试构建（不抢焦点）：scripts/run-driven.sh [环境变量=值 ...]
# 套接字、进程号与日志按 worktree 目录名区分（/tmp/shotpoet-driver-<目录名>.sock、.pid，日志 /tmp/shotpoet-driven-<目录名>.log）；
# 之后用 scripts/drive.py <套接字> '命令' ... 驱动；结束时 scripts/stop-driven.sh
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
name="$(basename "$root")"
sock="/tmp/shotpoet-driver-$name.sock"
pidfile="/tmp/shotpoet-driver-$name.pid"
if [ -f "$pidfile" ]; then kill "$(cat "$pidfile")" 2>/dev/null || true; fi
rm -f "$sock"
cd "$root"
cargo build -p shotpoet --features driver 2>&1 | grep -E '^(error|warning: unused)' -A6 || true
env GPUI_KIT_DRIVER="socket:$sock" GPUI_KIT_DRIVER_SIZE=1280x800 "$@" nohup "$root/target/debug/shotpoet" >"/tmp/shotpoet-driven-$name.log" 2>&1 &
echo $! >"$pidfile"
echo "socket $sock"
