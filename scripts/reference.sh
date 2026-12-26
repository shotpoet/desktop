#!/bin/bash
# 旧客户端渲染层的参照渲染：在 http://127.0.0.1:${REFERENCE_PORT:-2904} 提供按桌面客户端布局渲染的旧界面，接本机模拟站点（scripts/mock_site.py），
# 用来逐像素对照原生界面。用法：REFERENCE_PORT=29xx MOCK_PORT=29xx scripts/reference.sh start|stop；多个代理同时用时各取自己的端口
# 打开方式：先在内置浏览器里访问一次 http://127.0.0.1:2904/agent，执行
#   document.cookie='sp_session=mock-session-token; path=/'; localStorage.setItem('sp-language','zh-CN')
# 再把视口设为 1280x800，访问 http://127.0.0.1:2904/agent/p1
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
case "${1:-start}" in
  start)
    cd "$HOME/projects/shotpoet/desktop-electron/ui"
    SHOTPOET_BACKEND="http://127.0.0.1:${MOCK_PORT:-29021}" nohup npx vite --config "$root/reference/vite.config.mjs" >/tmp/vite-reference.log 2>&1 &
    echo "reference renderer starting on :${REFERENCE_PORT:-2904}"
    ;;
  stop)
    pkill -f "vite --config $root/reference/vite.config.mjs" || true
    ;;
esac
