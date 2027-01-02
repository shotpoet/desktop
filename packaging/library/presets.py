#!/usr/bin/env python3
"""把 text/*.toml 按语言展开为编辑器的文字样式包。

用法：python3 packaging/library/presets.py <输出目录>，结果为 <输出目录>/<语言>/<标识>/preset.toml"""
import glob
import json
import os
import sys
import tomllib

from fonts import HERE, output_name, registry

LANGUAGES = {'zh-CN': 'Chinese', 'zh-TW': 'Chinese', 'en': 'English', 'ja': 'Japanese', 'es': 'Spanish'}


def toml(value):
    if isinstance(value, bool):
        return 'true' if value else 'false'

    if isinstance(value, (int, float)):
        return repr(value)

    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)

    if isinstance(value, list):
        return '[' + ', '.join(map(toml, value)) + ']'

    return '{ ' + ', '.join(f'{key} = {toml(item)}' for key, item in value.items()) + ' }'


def rows(table):
    return ''.join(f'{key} = {toml(value)}\n' for key, value in table.items())


def runs(source, words):
    """按行或按方括号标出的文字换成按字符计的区间，返回去掉方括号的文字与区间"""
    if 'line' in source:
        line = dict(source['line'])
        lines, index = words.split('\n'), line.pop('index')
        start = sum(len(text) + 1 for text in lines[:index])
        return words, [{'start': start, 'end': start + len(lines[index]), **line}]

    if 'key' in source:
        start, end = words.index('['), words.index(']') - 1
        return words.replace('[', '').replace(']', ''), [{'start': start, 'end': end, **source['key']}]

    return words, []


def preset(name, source, language, fonts):
    """返回 preset.toml 的内容与使用的字体键，编辑器自带字体的键为 None"""
    local = source['locale'][language]
    words, marked = runs(source, local['words'])
    key = local.get('font')
    font = fonts[key] if key else {'family': local['family'], 'weight': local['weight']}
    others = [source['locale'][other]['name'] for other in ('en', 'zh-CN') if other != language]
    head = {'id': f'shotpoet.{name}', 'version': source.get('version', 1), 'name': local['name'], 'language': LANGUAGES[language],
            'category': source['category'], 'order': source['order'], 'tags': others}

    if key:
        head['font'] = output_name(key, font)

    if 'offsetY' in source:
        head['offsetY'] = source['offsetY']

    style = dict(source['style'])
    finish = style.pop('finish', None)
    style = {'content': words, 'fontFamily': font['family'], 'fontWeight': font['weight'], 'fontSize': local['size'], **style}

    if 'tracking' in local:
        style['tracking'] = local['tracking']

    text = rows(head) + '\n[style]\n' + rows(style)

    for run in marked:
        text += '\n[[style.runs]]\n' + rows(run)

    if finish:
        text += '\n[style.finish]\n' + rows(finish)

    return text + '\n[motion]\n' + rows(source['motion']), key


def sources():
    for path in sorted(glob.glob(os.path.join(HERE, 'text', '*.toml'))):
        with open(path, 'rb') as file:
            yield os.path.splitext(os.path.basename(path))[0], tomllib.load(file)


def main():
    out, fonts = sys.argv[1], registry()

    for name, source in sources():
        for language in LANGUAGES:
            folder = os.path.join(out, language, name)
            os.makedirs(folder, exist_ok=True)

            with open(os.path.join(folder, 'preset.toml'), 'w', encoding='utf-8') as file:
                file.write(preset(name, source, language, fonts)[0])


if __name__ == '__main__':
    main()
