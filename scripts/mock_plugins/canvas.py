"""画布项目、节点与协作模拟数据，生成结果使用 `mock_files` 里的媒体文件。"""
from datetime import datetime, timezone
import json
from queue import Empty, SimpleQueue
import re
import time


def now():
    return time.time_ns() // 1_000_000


def find(items, key):
    return next((item for item in items if item['key'] == key), None)


def board(number, name, agent=None):
    key = f'cv{number}'
    page = f'b{number}'
    return {
        'project': {'key': key, 'slug': key, 'name': name, 'agent': agent, 'board': page, 'updatedAt': now()},
        'board': {'key': page, 'mode': 'free', 'viewport': None, 'layoutVersion': 2},
        'nodes': [], 'groups': [], 'frames': [], 'comments': [], 'share': None, 'removals': {}, 'removed': [], 'sessions': [],
        'listeners': {},
    }


def project(data):
    covers = [n['generation']['outputs'][0] for n in reversed(data['nodes']) if 'generation' in n]
    return dict(data['project'], nodes=len(data['nodes']), covers=covers[:4])


def node(key, kind, x, y, **values):
    base = {'key': key, 'kind': kind, 'x': x, 'y': y, 'createdAt': now(), 'order': 0, 'inputs': [], 'chosen': 0}
    base.update(values)
    return base


def generation(number, draft):
    kind = draft['kind']
    file = {'video': 'sb-a.mp4', 'audio': 'tone.mp3'}.get(kind, 'img-b.jpg' if number else 'img-a.png')
    record = dict(draft, key=f'canvasg{number}', id=9000 + number, title='', refs=[], credits=12, agent=None,
                  createdAt=datetime.now(timezone.utc).isoformat(timespec='milliseconds') if number else '2000-01-01T00:00:00Z')
    output = {'kind': kind, 'width': 640, 'height': 360, 'file': f'/api/files/{file}', 'status': 'succeeded',
              'credits': 12, 'refundedCredits': 0, 'favorite': False, 'storageBytes': 1}
    if kind == 'image':
        output['image'] = output['file']
    if kind == 'video':
        output.update(video=output['file'], image='/api/files/sb-a.jpg')
    count = draft.get('outputs') or 1
    record['outputs'] = [dict(output, id=f'canvas{number}_{i}') for i in range(len(count) if isinstance(count, list) else count)]
    return record


EDIT_PRICES = {f'edit:{size}:{quality}': base * multiplier
               for size, base in [('1K', 4), ('2K', 8), ('4K', 16)]
               for quality, multiplier in [('low', 1), ('medium', 2), ('high', 3)]}


def form_values(raw, name):
    return re.findall(rb'name="' + name + rb'"\r\n\r\n(.*?)\r\n--', raw, re.S)


def refine(db, raw):
    payload = form_values(raw, b'payload')
    if not payload:
        return 400, {'message': '缺少重绘参数'}
    try:
        spec = json.loads(payload[0])
    except ValueError:
        return 400, {'message': '重绘参数无效'}
    tool = spec.get('tool')
    models = {'inpaint': 'image-inpainter', 'erase': 'object-eraser', 'outpaint': 'image-expander'}
    cost = EDIT_PRICES.get(f"edit:{spec.get('resolution')}:{spec.get('quality')}")
    if tool not in models or not spec.get('source') or not cost or spec.get('maxUnitCredits', 0) < cost:
        return 400, {'message': '重绘参数无效'}
    uploads = re.findall(rb'name="uploads"; filename="([^"]+)"', raw)
    if not uploads or uploads[-1] != b'mask.png' or (tool == 'outpaint' and len(uploads) != 2):
        return 400, {'message': '缺少蒙版或扩图底图'}
    if not re.search(rb'filename="mask\.png"[^\x00]*?\r\n\r\n\x89PNG\r\n\x1a\n', raw):
        return 400, {'message': '蒙版格式无效'}
    prompt = spec.get('prompt')
    result = generation(len(db['generated']) + 1, {
        'kind': 'image', 'model': models[tool], 'refined': tool, 'prompt': [prompt] if prompt else [],
        'resolution': spec['resolution'], 'quality': spec['quality'], 'ratio': '16:9', 'outputs': 1,
    })
    result.update(refs=[spec['source']], credits=cost)
    result['outputs'][0]['credits'] = cost
    db['generated'].append(result)
    return 201, {'generation': result, 'credits': 120 - cost}


def film_size(raw):
    start = raw.find(b'name="file"; filename=')
    if start < 0:
        return 0
    start = raw.find(b'\r\n\r\n', start) + 4
    end = raw.find(b'\r\n' + raw[:raw.index(b'\r\n')], start)
    return max(0, end - start)


def upload_film(state, key, raw):
    edit = state.get('board_edits', {}).get('plans', {}).get(key)
    if not edit:
        return 404, {}
    timelines = form_values(raw, b'timeline')
    try:
        timeline = json.loads(timelines[0]) if timelines else {}
    except ValueError:
        return 400, {'message': '时间线格式无效'}
    if not isinstance(timeline, dict) or not timeline.get('tracks'):
        return 400, {'message': '缺少时间线'}
    db = init(state)
    parts = db.setdefault('parts', {})
    ids = [part.decode() for part in form_values(raw, b'part')]
    size = film_size(raw)
    if ids:
        if size or len(ids) != len(set(ids)) or any(part not in parts for part in ids):
            return 400, {'message': '成片分段无效'}
        size = sum(parts.pop(part) for part in ids)
    elif not 0 < size <= 90 * 1024 * 1024:
        return 400, {'message': '成片大小无效'}
    films = db.setdefault('films', {})
    asset = f'film{time.time_ns()}'
    output = {'id': asset, 'kind': 'video', 'status': 'succeeded', 'width': 640, 'height': 360, 'duration': 4,
              'file': '/api/files/film-1.mp4', 'video': '/api/files/film-1.mp4', 'image': '/api/files/poster-a.jpg',
              'credits': 0, 'refundedCredits': 0, 'favorite': False, 'storageBytes': size}
    title = f"{edit.get('name') or '画布剪辑'} v{len(films) + 1}.mp4"
    films[asset] = {'title': title, 'kind': 'video', 'output': output, 'createdAt': datetime.now(timezone.utc).isoformat()}
    return 201, films[asset]


def launch(db, nodes, target, options):
    draft = options or target.get('draft') or target['generation']
    result = generation(len(db['generated']) + 1, draft)
    for link in target.get('inputs') or []:
        if link.get('role') != 'ref':
            continue
        source = find(nodes, link['node']) or {}
        outputs = source.get('generation', {}).get('outputs') or [source.get('upload', {}).get('output', {})]
        index = link.get('index', 0)
        if 0 <= index < len(outputs) and (file := outputs[index].get('file')):
            result['refs'].append(file)
    db['generated'].append(result)
    versions = target.get('versions') or ([target['generation']['key']] if 'generation' in target else [])
    target.update(kind='generation', generation=result, versions=versions + [result['key']], chosen=0)
    target.pop('draft', None)
    return result


def init(state):
    if 'canvas' in state:
        return state['canvas']
    sample = board(1, '雨夜街景', {'key': 'p1', 'name': '夜景短片'})
    draft = {'kind': 'image', 'model': 'gpt-image', 'prompt': ['雨夜的街角，橱窗里的灯照亮一把透明雨伞。'],
             'ratio': '16:9', 'quality': '', 'resolution': '1K', 'outputs': 1}
    original = generation(0, draft)
    sample['nodes'] = [
        node('n1', 'text', 136, 0, name='场景描述', text='末班车驶出街口，雨水顺着站牌落下。\n\n镜头贴近路面，倒影里有人撑伞走来。'),
        node('n2', 'generation', 0, 448, name='构图参考', generation=original),
        node('n3', 'draft', 824, 224, name='街口远景', draft=draft, inputs=[
            {'node': 'n2', 'index': 0, 'role': 'ref'}, {'node': 'n1', 'index': 0, 'role': 'prompt'}]),
    ]
    state['canvas'] = {'boards': [sample], 'original': original, 'generated': [], 'count': 1, 'templates': []}
    return state['canvas']


def after(method, path, query, body, state, result):
    if method == 'GET' and path == '/api/uploads' and 'canvas' in state:
        return 200, result[1] + list(state['canvas'].get('films', {}).values())
    if method == 'GET' and path == '/api/generations' and 'canvas' in state:
        return 200, result[1] + state['canvas']['generated']
    return result


def add_node(db, data, values):
    options = dict(values)
    options.pop('layoutVersion', None)
    options.setdefault('key', f'n{time.time_ns()}')
    options.setdefault('x', None)
    options.setdefault('y', None)
    if 'generation' in options:
        record = find(db['generated'] + [db['original']], options['generation'])
        options['generation'] = record or db['original']
        if record and record.get('refined') and record.get('refs'):
            for source in data['nodes']:
                results = source.get('generation', {}).get('outputs') or [source.get('upload', {}).get('output', {})]
                match = next((i for i, item in enumerate(results) if item.get('file') == record['refs'][0]), None)
                if match is not None:
                    options['inputs'] = [{'node': source['key'], 'role': 'ref', 'index': match}]
                    break
    if 'asset' in options:
        asset = options.pop('asset')
        output = dict(db['original']['outputs'][0], id=asset)
        options['upload'] = db.get('films', {}).get(asset) or {
            'output': output, 'kind': 'image', 'title': '参考图', 'createdAt': db['original']['createdAt']}
    item = node(**options)
    data['nodes'].append(item)
    return item


def patch_nodes(data, body):
    changes = []
    for field in ('nodes', 'frames'):
        for patch in body.get(field, []):
            item = find(data[field], patch['key'])
            if item is None:
                return 404, {}
            if any(item.get(k) != v for k, v in patch.get('expect', {}).items()):
                return 409, {}
            if 'expectText' in patch and patch['expectText'] != item.get('text', ''):
                return 409, {}
            changes.append((field, item, patch))
    updated = []
    for field, item, patch in changes:
        item.update({k: v for k, v in patch.items() if k not in ('expect', 'expectText', 'unplaced')})
        if patch.get('unplaced'):
            item.update(x=None, y=None)
        if field == 'nodes' and any(k in patch for k in ('name', 'draft', 'text', 'inputs', 'bypass', 'frame')):
            updated.append(item)
    return 200, {'nodes': updated}


def publish(data, client, kind='change', **fields):
    event = json.dumps(dict(fields, kind=kind, client=client))
    for peer, queue in list(data['listeners'].items()):
        if peer != client:
            queue.put(f'data: {event}\n\n'.encode())


def live(http, data, client):
    listeners = data['listeners']
    queue = listeners[client] = SimpleQueue()
    http.send_response(200)
    http.send_header('Content-Type', 'text/event-stream')
    http.send_header('Cache-Control', 'no-cache')
    http.end_headers()
    publish(data, client, 'join', presence={'user': client, 'name': '测试用户'})
    try:
        http.wfile.write(b': ready\n\n')
        while listeners.get(client) is queue:
            try:
                chunk = queue.get(timeout=3)
            except Empty:
                chunk = b': heartbeat\n\n'
            http.wfile.write(chunk)
    except ConnectionError:
        pass
    finally:
        if listeners.get(client) is queue:
            del listeners[client]
            publish(data, client, 'leave')


def board_request(method, part, body, db, data):
    nodes = data['nodes']
    layout = data['board']
    if part == 'delta':
        return 200, {'name': data['project']['name'], 'mode': layout['mode'], 'nodes': nodes, 'total': len(nodes),
                     'groups': data['groups'], 'frames': data['frames'], 'removed': data['removed'], 'running': False, 'at': now()}
    if part == 'share':
        if method == 'PUT':
            data['share'] = {'token': 'canvas-share', 'access': body['access']}
        elif method == 'DELETE':
            data['share'] = None
            return 204, None
        return 200, data['share']
    if part == 'sessions':
        if method == 'GET':
            return 200, data['sessions']
        item = {'key': f'cs{time.time_ns()}', 'title': body.get('title', ''), 'status': 'idle', 'pending': False,
                'step': '', 'updatedAt': datetime.now(timezone.utc).isoformat()}
        data['sessions'].insert(0, item)
        return 201, item
    if part == 'comments':
        if method == 'GET':
            return 200, data['comments']
        parent = find(data['comments'], body.get('parent'))
        item = dict({'x': 0, 'y': 0}, **body, key=f'c{time.time_ns()}', author='测试用户', mine=True, resolved=False, createdAt=now(), replies=[])
        (parent['replies'] if parent else data['comments']).append(item)
        return 201, {'key': item['key']}
    if part == 'layout':
        layout.update({k: body[k] for k in ('mode', 'viewport', 'layoutVersion') if k in body})
        for item in nodes:
            if body.get('clearPositions'):
                item.update(x=None, y=None)
            if item['key'] in body.get('positions', {}):
                item['x'], item['y'] = body['positions'][item['key']]
        return 204, None
    if part == 'nodes':
        if method == 'POST':
            return 201, add_node(db, data, body)
        return patch_nodes(data, body)
    if part == 'nodes/batch':
        data['frames'].extend(body.get('frames', []))
        return 201, {'nodes': [add_node(db, data, item) for item in body['nodes']]}
    if part == 'removals':
        token = f'r{time.time_ns()}'
        ids = set(body['nodes'])
        if body.get('subtree'):
            while True:
                children = {n['key'] for n in nodes if n['inputs'] and n['inputs'][0]['node'] in ids}
                if children <= ids:
                    break
                ids.update(children)
        saved = [n for n in nodes if n['key'] in ids]
        data['nodes'] = [n for n in nodes if n['key'] not in ids]
        affected = {n['key']: n['inputs'] for n in data['nodes'] if any(i['node'] in ids for i in n['inputs'])}
        data['removals'][token] = (saved, affected)
        data['removed'].extend(ids)
        for item in data['nodes']:
            item['inputs'] = [i for i in item['inputs'] if i['node'] not in ids]
        return 200, {'removal': token, 'removed': list(ids), 'changed': []}
    if part.startswith('removals/') and part.endswith('/restore'):
        saved, affected = data['removals'].pop(part.split('/')[1], ([], {}))
        nodes.extend(saved)
        data['removed'] = [k for k in data['removed'] if not find(saved, k)]
        for item in nodes:
            if item['key'] in affected:
                item['inputs'] = affected[item['key']]
        return 200, {'nodes': saved, 'groups': data['groups'], 'changed': []}
    if part == 'groups':
        group = {'key': f'g{time.time_ns()}', 'name': '编组', 'members': [], 'hidden': False, 'color': 0, 'sort': 0}
        group.update(body)
        data['groups'].append(group)
        return 201, group
    if part == 'frames':
        frame = dict(body)
        for key in frame.pop('members', []):
            find(nodes, key)['frame'] = frame['key']
        data['frames'].append(frame)
        return 201, frame
    if part.startswith('frames/') and method == 'DELETE':
        key = part.split('/')[1]
        data['frames'] = [f for f in data['frames'] if f['key'] != key]
        for item in nodes:
            if item.get('frame') == key:
                item.pop('frame')
        return 204, None
    if part == 'runs':
        members = []
        for member in body['members']:
            item = find(nodes, member['node'])
            record = launch(db, nodes, item, None)
            members.append(dict(member, generation=record['key'], status='launched'))
        data['run'] = {'key': 'run', 'members': members, 'status': 'done', 'createdAt': now(), 'updatedAt': now()}
        return 201, data['run']
    if part == 'run':
        return 200, {'run': data.get('run')}
    return 404, {}


def handle_http(method, path, query, body, state, headers):
    if method == 'POST' and path == '/api/uploads/parts':
        size = film_size(body.get('_raw', b''))
        if not 0 < size <= 32 * 1024 * 1024:
            return 400, {'message': '成片分段大小无效'}
        token = f'part{time.time_ns()}'
        init(state).setdefault('parts', {})[token] = size
        return 201, {'part': token}
    if method == 'POST' and (film := re.fullmatch(r'/api/canvas/edits/([^/]+)/exports', path)):
        return upload_film(state, film[1], body.get('_raw', b''))
    if method == 'GET' and path == '/api/refinement':
        return 200, {'credits': EDIT_PRICES, 'upscalers': [], 'resolutions': [], 'maxImagePixels': 3840 * 2160, 'maxVideoPixels': 0}
    if method == 'POST' and path == '/api/refinements':
        return refine(init(state), body.get('_raw', b''))
    sending = re.fullmatch(r'/api/agent/projects/([^/]+)/canvas', path)
    post = path == '/api/generations' and method == 'POST'
    session = re.fullmatch(r'/api/agent/sessions/(cs[0-9]+)(/messages|/stop)?', path)
    if not path.startswith('/api/canvas/') and not sending and not post and not session:
        return None
    client = headers.get('X-Canvas-Client', '')
    db = init(state)
    boards = db['boards']
    agents = {p['key']: {'key': p['key'], 'name': p['name']} for p in state.get('frame_projects', [])}
    body = body or {}
    if session:
        for data in boards:
            item = find(data['sessions'], session[1])
            if not item:
                continue
            messages = db.setdefault('messages', {}).setdefault(item['key'], [])
            if method == 'DELETE':
                data['sessions'].remove(item)
                return 204, None
            if session[2] != '/messages':
                item['title'] = body.get('title', item['title'])
                return 200, item
            if method == 'GET':
                start = int(query.get('after', ['0'])[0])
                end = int(query.get('before', [len(messages) + 1])[0])
                return 200, {'session': item, 'messages': [m for m in messages if start < m['seq'] < end], 'hasMore': False}
            item['updatedAt'] = datetime.now(timezone.utc).isoformat()
            text = body.get('text', '')
            if not item['title']:
                item['title'] = text[:24]
            message = {'role': 'user', 'seq': len(messages)+1, 'kind': 'text', 'createdAt': item['updatedAt'], 'content': {'text': text}}
            messages.extend([message, dict(message, role='agent', seq=len(messages)+2, content={'text': f"当前画布有 {len(data['nodes'])} 个节点。"})])
            return 201, message
        return 404, {}
    if post:
        payload = re.search(rb'name="payload"\r\n\r\n(.*?)\r\n--', body.get('_raw', b''), re.S)
        if payload:
            body = json.loads(payload.group(1))
        key = body.get('canvas', {}).get('node')
        if not key:
            return None
        path = f'/api/canvas/nodes/{key}/launch'
        body = {'draft': body}
    if path == '/api/canvas/agent-projects':
        taken = {p['project']['agent']['key'] for p in boards if p['project']['agent']}
        return 200, [v for k, v in agents.items() if k not in taken]
    if path == '/api/canvas/projects':
        if method == 'GET':
            return 200, sorted(map(project, boards), key=lambda p: p['updatedAt'], reverse=True)
        db['count'] += 1
        data = board(db['count'], body.get('name') or '未命名项目')
        boards.append(data)
        return 201, project(data)
    if sending:
        key = sending[1]
        if key not in agents:
            return 404, {}
        data = next((b for b in boards if (b['project']['agent'] or {}).get('key') == key), None)
        if not data:
            db['count'] += 1
            data = board(db['count'], agents[key]['name'], agents[key])
            boards.append(data)
        created = 0
        for key in body['shots']:
            if not find(data['nodes'], key):
                data['nodes'].append(node(key, 'draft', 776 * len(data['nodes']), 0, name='故事板段落', draft={
                    'kind': 'video', 'model': 'kling', 'ratio': '16:9', 'resolution': '720p', 'quality': '',
                    'duration': 5, 'outputs': 1, 'prompt': ['镜头缓慢推进，雨后的街道渐渐放晴。']}))
                created += 1
        data['project']['updatedAt'] = now()
        publish(data, client)
        return 200, {'project': project(data), 'nodes': body['shots'], 'created': created}

    collection, _, rest = path.removeprefix('/api/canvas/').partition('/')
    key, _, part = rest.partition('/')
    if collection == 'templates':
        if method == 'GET':
            return 200, db['templates']
        if method == 'POST':
            item = dict(body, key=f't{time.time_ns()}', createdAt=now())
            db['templates'].insert(0, item)
            return 201, item
        if item := find(db['templates'], key):
            if method == 'DELETE':
                db['templates'].remove(item)
                return 204, None
            item.update(body)
            return 200, item
    for data in boards:
        info = data['project']
        if collection == 'projects' and key == info['key']:
            if method == 'GET':
                return 200, {'project': project(data), 'board': data['board'], 'nodes': data['nodes'],
                             'groups': data['groups'], 'frames': data['frames'], 'at': now()}
            if part == 'agent':
                info['agent'] = agents.get(body.get('project'))
            elif method == 'DELETE':
                boards.remove(data)
                publish(data, client)
                return 204, None
            else:
                info['name'] = body['name']
            info['updatedAt'] = now()
            publish(data, client)
            return 200, project(data)
        if collection == 'boards' and info['board'] == key:
            if part == 'live':
                peer = query.get('client', [client])[0] or str(time.time_ns())
                return 200, lambda http: live(http, data, peer)
            if part == 'presence':
                peer = body.get('client', client)
                publish(data, peer, 'presence', presence=dict(body, user=peer, name='测试用户'))
                return 204, None
            response = board_request(method, part, body, db, data)
            if method != 'GET' and response[0] < 300 and part not in ('share', 'sessions'):
                info['updatedAt'] = now()
                publish(data, client, 'comments' if part == 'comments' else 'change')
            return response
        if collection in ('nodes', 'comments', 'groups'):
            items = data[collection]
            item = find(items, key)
            if collection == 'comments' and not item:
                for parent in items:
                    if item := find(parent['replies'], key):
                        items = parent['replies']
                        break
            if not item:
                continue
            info['updatedAt'] = now()
            if part == 'launch':
                result = launch(db, data['nodes'], item, body.get('draft'))
                publish(data, client)
                return 201, {'generation': result, 'credits': 108}
            if part == 'version':
                options = item['versions']
                if method == 'DELETE' and len(options) > 1:
                    options.remove(item['generation']['key'])
                record = find(db['generated'] + [db['original']], body.get('generation', options[-1]))
                if record:
                    item['generation'] = record
                publish(data, client)
                return 200, {'node': item, 'changed': []}
            if method == 'DELETE':
                items.remove(item)
            else:
                item.update(body)
            publish(data, client, 'comments' if collection == 'comments' else 'change')
            return (204, None) if method == 'DELETE' else (200, item)
    return 404, {}
