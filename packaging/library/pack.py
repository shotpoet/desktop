#!/usr/bin/env python3
"""把文字样式、转场与字体打包为客户端下载的素材库目录。

python3 packaging/library/pack.py keys
    生成签名密钥，已有时保留，输出客户端内置的根公钥

python3 packaging/library/pack.py build <字体目录> <Concat 目录> <输出目录>
    字体目录为 fonts.py 的输出。预览图由 Concat 的 concat-cli 与 text_cards 渲染，先在 Concat 的 src 目录运行：
    cargo build -p concat-cli && cargo build -p concat-host --example text_cards

密钥目录为 ~/.config/shotpoet/library，可用环境变量 SHOTPOET_LIBRARY_KEYS 指定。需要 Pillow 与 openssl。
撤回的素材写入 recalled.json，格式为 [{"id": "shotpoet.blink"}]，只撤回一个版本时加上 "version"。"""
import base64
import glob
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import time
import tomllib
from concurrent.futures import ThreadPoolExecutor

from PIL import Image

from fonts import HERE, output_name, registry
from presets import LANGUAGES, preset, sources

KEYS = os.environ.get('SHOTPOET_LIBRARY_KEYS') or os.path.expanduser('~/.config/shotpoet/library')
KEYS_CONTEXT = b'concat-library-keys-v1\n'
INDEX_CONTEXT = b'concat-library-index-v1\n'
DOCUMENTS = '/api/app/v1/library/doc/library'
WORKING = 'shotpoet-1'
# 客户端不再取用索引中新内容的期限
VALID = 10 * 365 * 24 * 3600
CARD_BYTES = 60 * 1024
# 编辑器的语言代码
CODES = {'zh-CN': 'zh-Hans'}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(',', ':')).encode()


def openssl(*args):
    return subprocess.run(['openssl', *args], check=True, capture_output=True).stdout


def public(name):
    """私钥对应的原始公钥，base64"""
    der = openssl('pkey', '-in', os.path.join(KEYS, name), '-pubout', '-outform', 'DER')

    return base64.b64encode(der[-32:]).decode()


def sign(name, context, payload):
    with tempfile.NamedTemporaryFile() as file:
        file.write(context + payload)
        file.flush()
        signature = openssl('pkeyutl', '-sign', '-rawin', '-inkey', os.path.join(KEYS, name), '-in', file.name)

    return {'payload': payload.decode(), 'signature': base64.b64encode(signature).decode()}


def keys():
    os.makedirs(KEYS, mode=0o700, exist_ok=True)

    for name in ('root.pem', 'working.pem'):
        path = os.path.join(KEYS, name)
        if not os.path.exists(path):
            with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'wb') as file:
                file.write(openssl('genpkey', '-algorithm', 'ed25519'))

    signed = os.path.join(KEYS, 'keys.json')
    if not os.path.exists(signed):
        payload = compact({'format': 1, 'serial': 1, 'keys': [{'id': WORKING, 'ed25519': public('working.pem')}]})
        with open(signed, 'wb') as file:
            file.write(compact(sign('root.pem', KEYS_CONTEXT, payload)))

    print(public('root.pem'))


class Library:
    """输出目录，文件名取自内容的校验值"""

    def __init__(self, out):
        self.out = out

    def write(self, path, data):
        place = self.out + path
        os.makedirs(os.path.dirname(place), exist_ok=True)

        with open(place, 'wb') as file:
            file.write(data)

        return {'path': path, 'sha256': sha256(data), 'bytes': len(data)}

    def item(self, name, files):
        document = compact({'id': name, 'files': [{'path': path, 'sha256': sha256(text.encode()), 'text': text} for path, text in files]})

        return self.write(f'{DOCUMENTS}/item/{sha256(document)}.json', document)

    def card(self, picture, size):
        """写入不超过 60 KB 的预览图"""
        picture = picture.convert('RGB')
        assert picture.size == size, f'预览图尺寸为 {picture.size}'

        for quality in (90, 84, 78, 70, 60):
            data = io.BytesIO()
            picture.save(data, 'JPEG', quality=quality, optimize=True, progressive=True)
            if data.tell() <= CARD_BYTES:
                break

        data = data.getvalue()
        assert len(data) <= CARD_BYTES, '预览图超过 60 KB'

        return self.write(f'{DOCUMENTS}/card/{sha256(data)}.jpg', data)


def published_fonts(library, folder, fonts):
    """写入可发布的字体，返回目录中的登记项"""
    listed = {}

    for key, font in fonts.items():
        if font.get('publish') is False:
            continue

        name = output_name(key, font)
        with open(os.path.join(folder, name), 'rb') as file:
            data = file.read()

        assert len(data) <= 8 * 1024 * 1024, f'{name} 超过 8 MB'
        stem, end = os.path.splitext(name)
        listed[key] = {'file': name, **library.write(f'/library/fonts/{stem}.{sha256(data)[:12]}{end}', data)}

    return listed


def text_styles(library, concat, folder, fonts, listed, language, work):
    """一种语言的文字样式，跳过字体不能发布的"""
    made = []
    place = os.path.join(work, language)

    for name, source in sources():
        text, key = preset(name, source, language, fonts)
        if key and key not in listed:
            print(f'{language} 跳过 {name}：字体 {fonts[key]["original"]} 未发布')
            continue

        os.makedirs(os.path.join(place, 'presets', name))
        with open(os.path.join(place, 'presets', name, 'preset.toml'), 'w', encoding='utf-8') as file:
            file.write(text)

        made.append((text, key))

    painter = os.path.join(concat, 'src/target/debug/examples/text_cards')
    subprocess.run([painter, os.path.join(place, 'presets'), folder, os.path.join(place, 'cards')], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    cards = {os.path.basename(path)[4:-4]: path for path in glob.glob(os.path.join(place, 'cards', '*.png'))}
    packages = []

    for text, key in made:
        head = tomllib.loads(text)
        entry = {'id': head['id'], 'kind': 'text', 'name': head['name'], 'category': head['category'], 'version': head['version'], 'order': head['order'],
                 'tags': head['tags'], 'item': library.item(head['id'], [('preset.toml', text)])}

        if key:
            entry['font'] = listed[key]['file']

        with Image.open(cards[head['id']]) as picture:
            entry['card'] = library.card(picture, (320, 180))

        packages.append(entry)

    return packages


def transitions(library, concat, work):
    """每个转场的清单、着色器、译名与预览图"""
    command = os.path.join(concat, 'src/target/debug/concat-cli')
    still = os.path.join(concat, 'src/crates/concat-host/assets/card-still.jpg')
    root = os.path.join(HERE, 'transitions')

    def made(folder):
        subprocess.run([command, 'check', folder], check=True, capture_output=True)

        with open(os.path.join(folder, 'effect.toml'), encoding='utf-8') as file:
            manifest = file.read()

        with open(os.path.join(folder, 'effect.wgsl'), encoding='utf-8') as file:
            shader = file.read()

        with open(os.path.join(folder, 'names.toml'), 'rb') as file:
            names = tomllib.load(file)

        data = tomllib.loads(manifest)
        out = os.path.join(work, os.path.basename(folder) + '.png')
        subprocess.run([command, 'preview', still, out, '--effect', data['effect']['id'], '--packages', root, '--width', '360', '--height', '360',
                        '--progress', str(data['card']['progress'])], check=True, capture_output=True)

        with Image.open(out) as picture:
            return data['effect'], manifest, shader, names, library.card(picture, (360, 360))

    with ThreadPoolExecutor(6) as pool:
        return list(pool.map(made, sorted(glob.glob(os.path.join(root, '*')))))


def transition_packages(library, made, language):
    packages = []

    for head, manifest, shader, names, card in made:
        line = f'name = {json.dumps(head["name"])}\n'
        assert manifest.count(line) == 1, head['id']
        name = names[language]
        text = manifest.replace(line, f'name = {json.dumps(name, ensure_ascii=False)}\n')
        packages.append({'id': head['id'], 'kind': 'transition', 'name': name, 'category': head['category'], 'version': head.get('version', 1), 'order': head['order'],
                         'tags': [names[other] for other in ('en', 'zh-CN') if other != language],
                         'item': library.item(head['id'], [('effect.toml', text), ('effect.wgsl', shader)]), 'card': card})

    return packages


def build(folder, concat, out):
    assert not os.path.exists(out) or not os.listdir(out), f'{out} 不是空目录'
    library, fonts, packs = Library(out.rstrip('/')), registry(), []

    with tempfile.TemporaryDirectory() as work:
        listed = published_fonts(library, folder, fonts)
        made = transitions(library, concat, work)

        for language in LANGUAGES:
            styles = text_styles(library, concat, folder, fonts, listed, language, work)
            document = compact({'format': 2, 'packages': styles + transition_packages(library, made, language), 'fonts': list(listed.values())})
            digest, slug = sha256(document), f'shotpoet-{language.lower()}'
            library.write(f'/packs/{slug}-{digest[:12]}.json', document)
            packs.append({'slug': slug, 'language': CODES.get(language, language), 'versions': [{
                'version': digest[:12], 'share': 100, 'needs': {'pack': 2, 'package': 2, 'abilities': ['text']},
                'manifest': f'/packs/{slug}-{digest[:12]}.json', 'sha256': digest, 'bytes': len(document)}]})
            print(f'{language}：文字样式 {len(styles)}，转场 {len(made)}')

    now = int(time.time())
    recalled = os.path.join(HERE, 'recalled.json')
    index = {'format': 1, 'serial': now, 'issued': now, 'expires': now + VALID, 'packs': packs, 'recalled': []}

    if os.path.exists(recalled):
        with open(recalled, encoding='utf-8') as file:
            index['recalled'] = json.load(file)

    with open(os.path.join(KEYS, 'keys.json'), encoding='utf-8') as file:
        signed = json.load(file)

    library.write('/api/app/v1/library/effects', compact({'keys': signed, 'index': {**sign('working.pem', INDEX_CONTEXT, compact(index)), 'key': WORKING}}))
    print(f'字体 {len(listed)}，共 {sum(len(files) for _, _, files in os.walk(out))} 个文件')


if __name__ == '__main__':
    match sys.argv[1:]:
        case ['keys']:
            keys()
        case ['build', folder, concat, out]:
            build(folder, concat, os.path.abspath(out))
        case _:
            sys.exit(__doc__)
