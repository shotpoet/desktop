#!/usr/bin/env python3
"""向以 GPUI_KIT_DRIVER=socket:<路径> 启动的客户端发送界面驱动命令，每行一条，打印每条的回复。
用法：scripts/drive.py <socket> 'click label:登录' 'screenshot /tmp/a.png' ..."""
import socket
import sys
import time

path, commands = sys.argv[1], sys.argv[2:]
client = socket.socket(socket.AF_UNIX)

for _ in range(100):
    try:
        client.connect(path)
        break
    except OSError:
        time.sleep(0.1)
else:
    sys.exit(f'无法连接 {path}')

stream = client.makefile('rw', encoding='utf-8', newline='\n')

for command in commands:
    stream.write(command + '\n')
    stream.flush()
    print(stream.readline().strip())
