#!/bin/sh
# 生成导出与预览验证用的测试素材（ffmpeg lavfi），输出到本目录
cd "$(dirname "$0")" || exit 1
ffmpeg -hide_banner -loglevel error -y -f lavfi -i 'testsrc2=size=640x360:rate=30:duration=4' -f lavfi -i 'sine=frequency=440:duration=4' -c:v libx264 -preset veryfast -crf 30 -pix_fmt yuv420p -c:a aac -b:a 64k -shortest clip-a.mp4
ffmpeg -hide_banner -loglevel error -y -f lavfi -i 'smptebars=size=640x360:rate=30:duration=4' -f lavfi -i 'sine=frequency=660:duration=4' -c:v libx264 -preset veryfast -crf 30 -pix_fmt yuv420p -c:a aac -b:a 64k -shortest clip-b.mp4
ffmpeg -hide_banner -loglevel error -y -f lavfi -i 'mandelbrot=size=360x640:rate=30' -t 3 -c:v libx264 -preset veryfast -crf 32 -pix_fmt yuv420p clip-c.mp4
ffmpeg -hide_banner -loglevel error -y -f lavfi -i 'sine=frequency=220:duration=8' -c:a libmp3lame -b:a 48k music.mp3
ffmpeg -hide_banner -loglevel error -y -i clip-a.mp4 -frames:v 1 -vf scale=320:-2 poster-a.jpg
cp clip-b.mp4 film-1.mp4
