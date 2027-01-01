"""按画布隔离的时间线、剪辑节点、粗剪和语音识别，资源库导出由 `canvas.py` 处理。"""
from copy import deepcopy
import json
import re
import time


def create(db, board, body):
    db['next'] += 1
    key = f"cut{db['next']}"
    timeline = body.get('timeline') or {'tracks': [{'key': 'main', 'kind': 'video', 'main': True, 'items': []}]}
    edit = {'board': board, 'key': key, 'revision': 1, 'name': body.get('name') or '剪辑方案', 'timeline': deepcopy(timeline)}
    db['plans'][key] = edit
    return edit


def save(db, edit, body, created=False):
    key = (edit['key'], body.get('client'))
    seq = body.get('clientSeq')
    if seq and seq <= db['seq'].get(key, 0):
        return 200, edit
    if body.get('revision') not in (None, edit['revision']):
        return 409, {'error': '方案已在别处保存', 'edit': edit}
    if seq:
        db['seq'][key] = seq
    if not created:
        edit['revision'] += 1
        edit['timeline'] = deepcopy(body['timeline'])
    return (201 if created else 200), edit


def rough_cut(db, edit, body):
    timeline = deepcopy(edit['timeline'])
    main = next((track for track in timeline['tracks'] if track.get('main')), {})
    if not main.get('items'):
        return 400, {'error': '请先在主轨加入片段'}
    timeline['tracks'] = [main]
    result = create(db, edit['board'], dict(body, timeline=timeline))

    def stream(http):
        http.send_response(200)
        http.send_header('Content-Type', 'text/event-stream')
        http.end_headers()
        payload = json.dumps({'status': 201, 'body': result}).encode()
        http.wfile.write(b'event: result\ndata: ' + payload + b'\n\n')

    return 200, stream


def describe(edit):
    timeline = edit['timeline']
    main = next((track for track in timeline['tracks'] if track.get('main')), {})
    items = main.get('items') or []
    seconds = sum(item.get('duration') or item.get('out', 0) - item.get('in', 0) for item in items)
    return {'edit': edit['key'], 'revision': edit['revision'], 'name': edit['name'], 'ratio': timeline.get('ratio') or '16:9',
            'clips': len(items), 'seconds': seconds, 'cover': '/api/files/sb-a.jpg' if items else ''}


def place(edit, state):
    """剪辑节点与方案一一对应，重复放置时返回原节点"""
    data = next((item for item in state['canvas']['boards'] if item['board']['key'] == edit['board']), None)
    if not data:
        return 404, {}
    for node in data['nodes']:
        if node.get('cut', {}).get('edit') == edit['key']:
            return 200, node
    right = max([node.get('x') or 0 for node in data['nodes']], default=0)
    node = {'key': f'n{time.time_ns()}', 'kind': 'tool', 'x': right + 800, 'y': 0, 'createdAt': time.time_ns() // 1_000_000,
            'order': len(data['nodes']), 'inputs': [], 'chosen': 0, 'cut': describe(edit)}
    data['nodes'].append(node)
    return 201, node


def refresh(edit, state):
    for data in state.get('canvas', {}).get('boards', []):
        for node in data['nodes']:
            if node.get('cut', {}).get('edit') == edit['key']:
                node['cut'] = describe(edit)


def handle(method, path, query, body, state):
    collection = re.fullmatch(r'/api/canvas/boards/([^/]+)/edits', path)
    item = re.fullmatch(r'/api/canvas/edits/([^/]+)(?:/(roughcut|transcribe|node))?', path)
    speech = re.fullmatch(r'/api/canvas/transcriptions/([^/]+)(/applied)?', path)
    if path == '/api/canvas/transcription':
        return 200, {'available': True, 'creditsPerMinute': 5, 'usable': 120}
    if not (collection or item or speech):
        return None
    db = state.setdefault('board_edits', {'next': 0, 'plans': {}, 'defaults': {}, 'seq': {}, 'jobs': {}})
    plans = db['plans']
    if collection:
        board = collection[1]
        if method == 'GET':
            return 200, [edit for edit in plans.values() if edit['board'] == board]
        if method == 'POST':
            token = (board, body.get('clientKey'))
            existing = plans.get(db['defaults'].get(token))
            if existing:
                return save(db, existing, body)
            edit = create(db, board, body)
            if token[1]:
                db['defaults'][token] = edit['key']
            return save(db, edit, body, created=True)
        return 405, {}
    if speech:
        job = db['jobs'].get(speech[1])
        if not job:
            return 404, {}
        if method == 'POST' and speech[2]:
            job.pop('transcription', None)
            return 204, None
        return 200, {'key': speech[1], 'status': 'done', 'credits': 1, 'refunded': 0,
                     'segments': [{'text': '这场雨还没停。', 'start': 0.2, 'end': 1.3}, {'text': '赶上末班车了。', 'start': 1.5, 'end': 2.8}]}
    edit = plans.get(item[1])
    if not edit:
        return 404, {}
    if method == 'POST' and item[2] == 'roughcut':
        return rough_cut(db, edit, body)
    if method == 'POST' and item[2] == 'node':
        return place(edit, state)
    if method == 'POST' and item[2] == 'transcribe':
        if not body.get('_raw', b'').startswith(b'RIFF'):
            return 400, {}
        key = f"speech{len(db['jobs']) + 1}"
        edit['transcription'] = {'key': key, 'status': 'done'}
        db['jobs'][key] = edit
        return 200, {'key': key, 'credits': 1, 'balance': 119}
    if method == 'PUT':
        result = save(db, edit, body)
        refresh(edit, state)
        return result
    if method == 'PATCH':
        edit.update(name=body['name'], revision=edit['revision'] + 1)
        return 200, edit
    if method == 'DELETE':
        plans.pop(edit['key'])
        return 204, None
    return 405, {}
