#!/bin/bash
# 停止本 worktree 的驱动模式应用：只按进程号结束，不影响其他 worktree 里运行的应用
root="$(cd "$(dirname "$0")/.." && pwd)"
pidfile="/tmp/shotpoet-driver-$(basename "$root").pid"
if [ -f "$pidfile" ]; then kill "$(cat "$pidfile")" 2>/dev/null || true; rm -f "$pidfile"; fi
