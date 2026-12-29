#!/bin/bash
# 按顺序下载，只有校验通过的文件才写入缓存

archive_sha256() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

download_verified() {
  local file="$1" expected="$2" url tmp
  shift 2
  if [[ -f "$file" && "$(archive_sha256 "$file")" == "$expected" ]]; then
    return 0
  fi
  tmp="$(mktemp "$file.XXXXXX")" || return 1
  for url in "$@"; do
    if curl -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 300 \
      --retry 3 --retry-all-errors --retry-max-time 180 -o "$tmp" "$url"; then
      if [[ "$(archive_sha256 "$tmp")" == "$expected" ]]; then
        mv -f "$tmp" "$file" && return 0
        break
      fi
      echo "校验和不符：$url" >&2
    fi
  done
  rm -f "$tmp"
  echo "无法获取校验通过的文件：$file" >&2
  return 1
}

download_ffmpeg_source() {
  local archive="ffmpeg-$FFMPEG_VERSION.tar.xz"
  download_verified "$1" "$FFMPEG_SOURCE_SHA256" "$FFMPEG_SOURCE_URL" \
    "https://sources.buildroot.net/ffmpeg/$archive" \
    "https://distfiles.macports.org/ffmpeg/$archive"
}
