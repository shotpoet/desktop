"""画布资源库的关联项目素材与账号角色库。"""

import re
import time
from datetime import datetime, timezone
from urllib.parse import unquote


def now():
    return time.time_ns() // 1_000_000


def library(state):
    if 'board_library' not in state:
        image = {'id': 'look-rain', 'kind': 'image', 'title': '雨衣造型', 'image': '/api/files/img-c.png',
                 'file': '/api/files/img-c.png', 'width': 360, 'height': 640, 'status': 'succeeded', 'favorite': True}
        sample = {'id': 'sample-rain', 'kind': 'audio', 'title': '旁白参考', 'file': '/api/files/tone.mp3',
                  'duration': 3, 'status': 'succeeded', 'favorite': False}
        video = {'id': 'shot-rain', 'kind': 'video', 'title': '雨夜车站', 'image': '/api/files/sb-a.jpg',
                 'video': '/api/files/sb-a.mp4', 'file': '/api/files/sb-a.mp4', 'width': 640, 'height': 360,
                 'duration': 3, 'status': 'succeeded', 'favorite': True}
        ts = now()
        role = {'key': 'role-rain', 'name': '旅客', 'description': '身穿深色雨衣',
                'looks': [{'key': 'look-1', 'name': '雨夜', 'media': {'file': image, 'output': 0}}],
                'sample': {'file': sample, 'output': 0}, 'voice': {'model': 'speech', 'spec': {'operation': 'speech', 'voice': 'voice'}},
                'createdAt': ts, 'updatedAt': ts}
        state['board_library'] = {'roles': [role], 'files': {i['id']: {'file': i, 'output': 0} for i in (image, sample, video)}}
        if db := state.get('canvas'):
            for output in (image, sample):
                db.setdefault('films', {})[output['id']] = {'title': output['title'], 'kind': output['kind'],
                    'output': output, 'createdAt': '2026-12-22T08:00:00Z'}
            db['generated'].append(dict(db['original'], id=99001, kind='video', key='canvasg99001', outputs=[video],
                                         title='雨夜车站', agent={'key': 'p1', 'name': '夜景短片'}, createdAt='2026-12-22T08:30:00Z'))
    return state['board_library']


def after(method, path, query, body, state, result):
    if method != 'GET' or 'canvas' not in state or path not in ('/api/uploads', '/api/generations', '/api/audio-models'):
        return result
    code, items = result
    if code != 200 or not isinstance(items, list):
        return result
    if path == '/api/audio-models':
        return code, [dict(m, style=True, speed={'min': 0.5, 'max': 2.0},
                           voices=[{'id': 'voice', 'name': '旁白'}, {'id': 'voice2', 'name': '独白'}])
                      if m.get('operation') == 'speech' else m for m in items]
    lib = library(state)
    db = state['canvas']
    if path == '/api/uploads':
        for up in items + list(db.get('films', {}).values()):
            if 'output' in up:
                lib['files'][up['output']['id']] = {'file': up['output'], 'output': 0}
    else:
        if not any(generation['key'] == db['original']['key'] for generation in items):
            items = [*items, db['original']]
        for generation in items + db['generated']:
            for index, output in enumerate(generation.get('outputs') or []):
                if output.get('status') == 'succeeded' and not output.get('deletedAt'):
                    lib['files'][output['id']] = {'file': output, 'generation': generation['key'], 'output': index}
    return code, items


def outputs(state):
    db = state.get('canvas', {})
    for item in library(state)['files'].values():
        yield item['file']
    for board in db.get('boards', []):
        for node in board['nodes']:
            if node.get('upload'):
                yield node['upload']['output']
            yield from (node.get('generation') or {}).get('outputs', [])


def collections(state, method, key, body):
    items = library(state).setdefault('collections', [])
    if method == 'GET' and not key:
        return 200, items
    if (method, bool(key)) not in (('POST', False), ('PATCH', True)):
        return 405, {}
    name = body.get('name', '').strip()
    names = body.get('names', [])
    ready = {item['id'] for item in outputs(state) if item.get('status') == 'succeeded' and not item.get('deletedAt')}
    if len(name) > 120 or len(names) > 1000 or not set(names) <= ready:
        return 400, {}
    if key:
        collection = next((c for c in items if c['key'] == key), None)
        if not collection:
            return 404, {}
    else:
        collection = {'key': f'collection{time.time_ns()}', 'name': 'Untitled', 'names': []}
        items.insert(0, collection)
    collection['name'] = name or collection['name']
    collection['updatedAt'] = datetime.now(timezone.utc).isoformat()
    if body.get('remove'):
        collection['names'] = [n for n in collection['names'] if n not in names]
    else:
        collection['names'] = list(dict.fromkeys(collection['names'] + names))
    return 200, {k: v for k, v in collection.items() if k != 'names'}


def handle(method, path, query, body, state):
    if match := re.fullmatch(r'/api/collections(?:/([^/]+))?', path):
        return collections(state, method, match[1], body)
    if method == 'PUT' and (match := re.fullmatch(r'/api/assets/([^/]+)/favorite', path)):
        files = [item for item in outputs(state) if item['id'] == unquote(match[1]) and not item.get('deletedAt')]
        if not files:
            return 404, {}
        for item in files:
            item['favorite'] = body['favorite']
        return 200, {}
    board = re.fullmatch(r'/api/canvas/boards/([^/]+)/assets', path)
    if method == 'GET' and board:
        data = next((b for b in state.get('canvas', {}).get('boards', []) if b['board']['key'] == board[1]), None)
        if not data:
            return 404, {}
        project = data['project'].get('agent')
        image = library(state)['files']['look-rain']['file']
        assets = [{'key': 'asset-rain', 'name': '旅客', 'kind': 'character', 'file': image, 'updatedAt': now()}]
        return 200, {'project': project, 'assets': assets if project else []}
    match = re.fullmatch(r'/api/characters(?:/([^/]+)(/looks)?)?', path)
    if not match:
        return None
    lib = library(state)
    roles = lib['roles']
    role = next((c for c in roles if c['key'] == match[1]), None)
    if match[1] and not role:
        return 404, {}
    if match[2]:
        if method != 'POST':
            return 405, {}
        name = body.get('name', '').strip()
        media = lib['files'].get(body.get('asset'))
        if len(name) > 40 or not media or media['file']['kind'] != 'image' or media['file'].get('deletedAt'):
            return 400, {}
        if any((look.get('media') or {}).get('file', {}).get('id') == body['asset'] for look in role['looks']):
            return 200, role
        if len(role['looks']) >= 20:
            return 400, {}
        role['looks'].append({'key': f'look{time.time_ns()}', 'name': name, 'media': media})
        role['updatedAt'] = max(now(), role['updatedAt'] + 1)
        return 200, role
    if method == 'GET' and not match[1]:
        return 200, roles
    if method == 'DELETE' and role:
        roles.remove(role)
        return 204, None
    if not ((method == 'POST' and not match[1]) or (method == 'PUT' and role)):
        return 405, {}
    if role and role['updatedAt'] != body.get('updatedAt'):
        return 409, {}
    name = body.get('name', '').strip()
    if not 0 < len(name) <= 80 or len(body.get('description', '')) > 2000 or len(body.get('looks', [])) > 20:
        return 400, {}
    previous = role or {}
    looks = []
    for look in body.get('looks', []):
        old = next((item for item in previous.get('looks', []) if item['key'] == look.get('key')), {})
        media = lib['files'].get(look['asset']) if 'asset' in look else old.get('media')
        if len(look.get('name', '')) > 40 or ('asset' in look and (not media or media['file']['kind'] != 'image')):
            return 400, {}
        looks.append({'key': old.get('key') or f'look{time.time_ns()}', 'name': look.get('name', ''), 'media': media})
    sample = lib['files'].get(body['sample']) if 'sample' in body else previous.get('sample')
    if body.get('sample') and (not sample or sample['file']['kind'] != 'audio'):
        return 400, {}
    if not role:
        role = {'key': f'role{time.time_ns()}', 'createdAt': now()}
        roles.insert(0, role)
    role.update(name=name, description=body.get('description', ''), looks=looks, sample=sample, voice=body.get('voice'),
                updatedAt=max(now(), role.get('updatedAt', 0) + 1))
    return (201 if method == 'POST' else 200), role
