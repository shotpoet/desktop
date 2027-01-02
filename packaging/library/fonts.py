#!/usr/bin/env python3
"""下载、校验并裁剪在线素材使用的字体，依赖 HarfBuzz 的 hb-subset。

用法：python3 packaging/library/fonts.py <原文件目录> <输出目录> [键 ...]

原文件目录里缺少的字体按 fonts.toml 的地址下载，校验值不符时停止。"""
import hashlib
import io
import os
import struct
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import zipfile
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
LIMIT = 8 * 1024 * 1024
OFL = 'https://scripts.sil.org/OFL'


def registry():
    with open(os.path.join(HERE, 'fonts.toml'), 'rb') as file:
        return tomllib.load(file)


def ideographs(encoding, high, low):
    found = set()

    for a in high:
        for b in low:
            try:
                char = bytes([a, b]).decode(encoding)
            except UnicodeDecodeError:
                continue

            if '\u4e00' <= char <= '\u9fff':
                found.add(ord(char))

    return found


def charset(wide):
    """GB 2312 全部汉字、假名、拉丁字母与标点；`wide` 时另含 Big5 常用字与 JIS 第一水准"""
    chars = ideographs('gb2312', range(0xb0, 0xf8), range(0xa1, 0xff))

    if wide:
        chars |= ideographs('big5', range(0xa4, 0xc7), [*range(0x40, 0x7f), *range(0xa1, 0xff)])
        chars |= ideographs('euc_jp', range(0xb0, 0xd0), range(0xa1, 0xff))

    for first, last in [(0x20, 0x7e), (0xa0, 0x17f), (0x2010, 0x2027), (0x2030, 0x205e), (0x20a0, 0x20bf), (0x2100, 0x2122),
                        (0x2160, 0x217f), (0x2190, 0x2199), (0x2460, 0x2473), (0x25a0, 0x25ff), (0x2600, 0x2606), (0x3000, 0x30ff),
                        (0xff01, 0xffe5)]:
        chars |= set(range(first, last + 1))

    return chars


def tables(data):
    count = struct.unpack('>H', data[4:6])[0]
    found = {}

    for index in range(count):
        tag, _, offset, length = struct.unpack('>4sIII', data[12 + 16 * index:28 + 16 * index])
        found[tag] = data[offset:offset + length]

    return found


def names(data):
    table = tables(data)[b'name']
    _, count, strings = struct.unpack('>HHH', table[:6])
    found = {}

    for index in range(count):
        platform, _, language, name, length, offset = struct.unpack('>6H', table[6 + 12 * index:18 + 12 * index])

        if platform == 3 and (language == 0x409 or name not in found):
            found[name] = table[strings + offset:strings + offset + length].decode('utf-16-be', 'replace')

    return found


def name_table(records):
    """`records`：(语言, 编号, 文字)，平台为 Windows、编码为 UTF-16"""
    records = sorted(records)
    head, strings = b'', b''

    for language, name, text in records:
        data = text.encode('utf-16-be')
        head += struct.pack('>6H', 3, 1, language, name, len(data), len(strings))
        strings += data

    return struct.pack('>HHH', 0, len(records), 6 + len(head)) + head + strings


def checksum(data):
    data += b'\0' * (-len(data) % 4)
    return sum(struct.unpack(f'>{len(data) // 4}I', data)) & 0xffffffff


def assemble(version, parts):
    count = len(parts)
    power = count.bit_length() - 1
    head = version + struct.pack('>4H', count, 16 << power, power, count * 16 - (16 << power))
    offset, body = 12 + 16 * count, b''
    parts[b'head'] = parts[b'head'][:8] + b'\0\0\0\0' + parts[b'head'][12:]

    for tag in sorted(parts):
        data = parts[tag]
        head += struct.pack('>4sIII', tag, checksum(data), offset + len(body), len(data))
        body += data + b'\0' * (-len(data) % 4)

        if tag == b'head':
            place = len(body) - len(data) - (-len(data) % 4)

    whole = bytearray(head + body)
    struct.pack_into('>I', whole, offset + place + 8, (0xb1b0afba - checksum(bytes(whole))) & 0xffffffff)
    return bytes(whole)


def renamed(data, font, original):
    """换上新名称，版权与许可写入名称表，字形表内的原名称按等长替换"""
    parts = tables(data)
    family, script = font['family'], font['family'].replace(' ', '')
    notice = original.get(0, '').strip() or font['original']
    records = [
        (0x409, 0, f'{notice}. Subset and renamed by ShotPoet from {font["url"]}'),
        (0x409, 1, family), (0x409, 2, 'Regular'), (0x409, 3, f'{script}-1'), (0x409, 4, family), (0x409, 5, 'Version 1.000'), (0x409, 6, script),
        (0x409, 13, 'This Font Software is licensed under the SIL Open Font License, Version 1.1.'), (0x409, 14, OFL),
        (0x804, 1, font['family_zh']), (0x804, 2, 'Regular'), (0x804, 4, font['family_zh']),
    ]
    parts[b'name'] = name_table(records)
    parts[b'OS/2'] = parts[b'OS/2'][:4] + struct.pack('>H', font['weight']) + parts[b'OS/2'][6:]

    if b'CFF ' in parts:
        parts[b'CFF '] = parts[b'CFF '].replace(b'SourceHan', b'ShotPoetH').replace(b'Source Han', b'ShotPoet H')

    return assemble(data[:4], parts)


def fetched(sources, font):
    path = os.path.join(sources, font['file'])

    if not os.path.isfile(path):
        if 'url' not in font:
            sys.exit(f'缺少 {path}，{font["original"]} 没有可直接下载的地址')

        with urllib.request.urlopen(font['url'], timeout=120) as reply:
            data = reply.read()

        if 'member' in font:
            data = zipfile.ZipFile(io.BytesIO(data)).read(font['member'])

        os.makedirs(sources, exist_ok=True)

        with open(path, 'wb') as file:
            file.write(data)

    with open(path, 'rb') as file:
        data = file.read()

    if hashlib.sha256(data).hexdigest() != font['sha256']:
        sys.exit(f'{path} 与登记的校验值不符')

    return path, data


def subset(path, wide, drop):
    with tempfile.TemporaryDirectory() as folder:
        chars, out = os.path.join(folder, 'chars'), os.path.join(folder, 'out')

        with open(chars, 'w', encoding='utf-8') as file:
            file.write('\n'.join(f'U+{char:04X}' for char in sorted(charset(wide))))

        subprocess.run(['hb-subset', path, f'--unicodes-file={chars}', '--no-hinting', '--layout-features=kern,liga,locl,mark,mkmk,ccmp',
                        *(f'--drop-tables+={table}' for table in drop), f'--output-file={out}'], check=True)

        with open(out, 'rb') as file:
            return file.read()


def output_name(key, font):
    return 'ShotPoet-' + key.title().replace('-', '') + os.path.splitext(font['file'])[1] if font['license'] == 'ofl' else font['file'].replace(' ', '')


def made(sources, out, key, font):
    path, data = fetched(sources, font)

    if font['license'] == 'ofl':
        original = names(data)

        for wide in (True, False):
            data = renamed(subset(path, wide, font.get('drop', [])), font, original)

            if len(data) <= LIMIT:
                break

    if len(data) > LIMIT:
        sys.exit(f'{font["original"]} 裁剪后为 {len(data)} 字节，超过上限')

    name = output_name(key, font)

    with open(os.path.join(out, name), 'wb') as file:
        file.write(data)

    return f'{key:15} {name:32} {len(data) / 1e6:5.2f} MB{"" if font["license"] == "ofl" and wide else "  只含简体" if font["license"] == "ofl" else "  原文件"}'


def main():
    sources, out, *keys = sys.argv[1:]
    fonts = {key: font for key, font in registry().items() if not keys or key in keys}
    os.makedirs(out, exist_ok=True)

    with ThreadPoolExecutor(6) as pool:
        for line in pool.map(lambda item: made(sources, out, *item), fonts.items()):
            print(line)


if __name__ == '__main__':
    main()
