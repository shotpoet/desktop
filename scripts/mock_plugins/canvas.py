"""画布项目、节点与协作模拟数据，生成结果使用 `mock_files` 里的媒体文件。"""
from datetime import datetime, timezone
import json
import mimetypes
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


def upload_media(state, body, extract):
    asset = f'media{time.time_ns()}'
    if extract:
        kind = 'audio' if body['kind'] == 'audio' else 'video'
        title = body['name']
        file = '/api/files/tone.mp3' if kind == 'audio' else '/api/files/sb-a.mp4'
        if not body.get('source') or (kind == 'video' and not 0.5 <= body['end'] - body['start'] <= 30):
            return 400, {'message': '截取参数无效'}
        size = 1
    else:
        raw = body.get('_raw', b'')
        match = re.search(rb'name="file"; filename="([^"]+)"\r\nContent-Type: ([^/]+)/[^\r]+\r\n\r\n', raw, re.I)
        if not match:
            return 400, {'message': '缺少上传文件'}
        title = match[1].decode()
        kind = match[2].decode()
        if kind == 'application':
            kind = (mimetypes.guess_type(title)[0] or '').split('/')[0]
        if kind not in ('image', 'video', 'audio'):
            return 400, {'message': '文件类型无效'}
        data = raw[match.end():raw.find(b'\r\n' + raw.split(b'\r\n', 1)[0], match.end())]
        size = len(data)
        file = f'/api/files/{asset}.' + title.rsplit('.', 1)[-1]
        state.setdefault('media', {})[file] = data
    output = dict(id=asset, kind=kind, status='succeeded', file=file, storageBytes=size, credits=0, favorite=False)
    if kind == 'image':
        output.update(image=file, width=640, height=360)
    if kind == 'video':
        output.update(video=file, image='/api/files/sb-a.jpg', width=640, height=360, duration=round(body.get('end', 3) - body.get('start', 0)))
    upload = dict(title=title, kind=kind, output=output, createdAt=datetime.now(timezone.utc).isoformat())
    init(state).setdefault('films', {})[asset] = upload
    return 201, upload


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
    if 'canvas' in draft:
        for field in ('refs', 'videos', 'audios'):
            result[field] = [file['url'] for file in draft.get(field, [])]
        if draft.get('endFrame'):
            result['endFrame'] = draft['endFrame']['url']
        for field in ('canvas', 'requestId', 'maxUnitCredits'):
            result.pop(field, None)
    sources = []
    for link in target.get('inputs') or []:
        if 'canvas' in draft or link.get('role') != 'ref':
            continue
        source = find(nodes, link['node']) or {}
        outputs = source.get('generation', {}).get('outputs') or [source.get('upload', {}).get('output', {})]
        index = link.get('index', 0)
        if 0 <= index < len(outputs) and (file := outputs[index].get('file')):
            result['refs'].append(file)
            sources.append(outputs[index]['id'])
    if sources:
        result.update(source=sources[0], sources=sources)
    db['generated'].append(result)
    versions = target.get('versions') or ([target['generation']['key']] if 'generation' in target else [])
    target.update(kind='generation', generation=result, versions=versions + [result['key']], chosen=0)
    target.pop('draft', None)
    return result


def marked_generation(db, body):
    request = body.get('requestId')
    if not request or body.get('kind') not in ('image', 'video') or not body.get('maxUnitCredits'):
        return 400, {'message': '标注生成参数无效'}
    result = next((g for g in db['generated'] if g.get('requestId') == request), None)
    if not result:
        result = generation(len(db['generated']) + 1, body)
        for field in ('refs', 'videos', 'audios'):
            result[field] = [item['url'] for item in body.get(field, [])]
        db['generated'].append(result)
    return 201, {'generation': result, 'credits': 108}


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
        if record and (record.get('source') or (record.get('refined') and record.get('refs'))):
            field, value = ('id', record['source']) if record.get('source') else ('file', record['refs'][0])
            for source in data['nodes']:
                results = source.get('generation', {}).get('outputs') or [source.get('upload', {}).get('output', {})]
                match = next((i for i, item in enumerate(results) if item.get(field) == value), None)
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


def motion_action(db, item, body):
    ratio, seconds = body['ratio'], body['seconds']
    request = body.get('request', '').strip()
    if not request and 'function draw(' not in item.get('text', ''):
        request = item.get('text', '').strip()
    if not request or len(request) > 2000 or ratio not in ('16:9', '9:16', '1:1', '4:3', '3:4') or not 1 <= seconds <= 30:
        return 400, {'message': '成片参数无效'}
    texts = db.setdefault('motionTexts', {})
    before = item.get('output') or f't{time.time_ns()}'
    texts[before] = item.get('text', '')
    versions = item.setdefault('versions', [])
    if before not in versions:
        versions.append(before)
    current = f't{time.time_ns()}'
    versions.append(current)
    texts[current] = (
        f'// video {ratio} {seconds}s\nfunction draw(ctx, t, env) {{\n'
        '  ctx.fillStyle = "#172343"\n  ctx.fillRect(0, 0, env.width, env.height)\n'
        '  ctx.fillStyle = "white"\n  ctx.textAlign = "center"\n  ctx.font = env.height * .055 + "px sans-serif"\n'
        f'  ctx.fillText({json.dumps(request[:12], ensure_ascii=False)}, env.width / 2, env.height * (.5 + .04 * Math.sin(t)), env.width * .86)\n}}'
    )
    item.update(output=current, text=texts[current])
    payload = json.dumps({'status': 200, 'body': item}).encode()

    def stream(http):
        http.send_response(200)
        http.send_header('Content-Type', 'text/event-stream')
        http.end_headers()
        http.wfile.write(b'event: result\ndata: ' + payload + b'\n\n')

    return 200, stream


def script_action(db, data, item, part, body):
    links = item.get('inputs', [])
    source = find(data['nodes'], links[0]['node']) if links else None
    story = item.get('text') or (source or {}).get('text') or '雨夜的车站'
    if part == 'describe':
        item['text'] = '站台灯照亮雨中的行人，镜头从远景推近。'
    elif part == 'write':
        item['text'] = story + '，水面泛起涟漪。' if body['action'] == 'expand' else story.strip().rstrip('。') + '。'
    elif part == 'breakdown':
        item['script'] = {
            'title': story.splitlines()[0][:24], 'style': '夜景，冷色调',
            'characters': [{'id': 'c1', 'name': '旅客', 'prompt': '穿长风衣的旅客'}],
            'scenes': [{'id': 'l1', 'name': '车站', 'prompt': '夜雨中的车站'}],
            'shots': [{'id': 's1', 'characters': ['c1'], 'scene': 'l1', 'seconds': 5, 'action': story,
                       'image': '@[c1] 走向 @[l1]', 'video': '缓慢推近', 'dialogue': ''}],
        }
    elif part == 'expand':
        created, frames = [], []
        for col, group in enumerate(('characters', 'scenes', 'shots')):
            rows = [row for row in item['script'][group] if row['id'] in body[group]]
            if not rows:
                continue
            frame = dict(key=f'f{time.time_ns()}', x=col * 1560, y=800, w=1480, h=len(rows) * 480,
                         title=body['titles'][col], locked=False, collapsed=False, color=col)
            frames.append(frame)
            for i, row in enumerate(rows):
                still, video = group != 'shots' or body['stills'], group == 'shots' and body['clips']
                refs = []
                for media in (['image'] if still else []) + (['video'] if video else []):
                    draft = dict(body[media], prompt=[row.get(media) or row.get('prompt') or row.get('action') or ''])
                    if media == 'video':
                        draft['duration'] = row['seconds']
                    child = add_node(db, data, dict(kind='draft', draft=draft, frame=frame['key'], inputs=refs,
                                                    x=frame['x'] + 48 + 720 * len(refs), y=880 + 480 * i))
                    created.append(child)
                    refs = [{'role': 'start', 'node': child['key'], 'index': 0}]
        data['frames'].extend(frames)
        return {'nodes': created, 'frames': frames}
    return item


def patch_nodes(data, body):
    changes = []
    for field in ('nodes', 'frames'):
        for patch in body.get(field, []):
            item = find(data[field], patch['key'])
            if item is None:
                return (409 if any(k.startswith('expect') for k in patch) else 404), {}
            if field == 'nodes' and patch.get('frame') and not find(data['frames'], patch['frame']):
                return (409 if 'expectFrame' in patch else 404), {}
            if 'expectPosition' in patch and data['board']['mode'] != 'free':
                return 409, {}
            if any(item.get(k) != v for k, v in patch.get('expect', {}).items()):
                return 409, {}
            for before, field_name in [('expectScript', 'script'), ('expectScene', 'scene'), ('expectText', 'text'), ('expectName', 'name'), ('expectFrame', 'frame'),
                                       ('expectCategory', 'category')]:
                if before in patch and patch[before] != item.get(field_name, ''):
                    return 409, {}
            if any(item.get(k) != v for k, v in patch.get('expectPosition', {}).items()):
                return 409, {}
            if 'expectSize' in patch and any(item.get(k) != patch['expectSize'].get(k) for k in ('width', 'height')):
                return 409, {}
            changes.append((field, item, patch))
    updated = []
    for field, item, patch in changes:
        item.update({k: v for k, v in patch.items() if not k.startswith('expect') and k not in ('unplaced', 'unsized')})
        if patch.get('unsized'):
            item.pop('width', None)
            item.pop('height', None)
        if patch.get('unplaced'):
            item.update(x=None, y=None)
        if field == 'nodes' and any(k in patch for k in ('name', 'draft', 'text', 'inputs', 'bypass', 'frame', 'scene', 'category', 'width', 'unsized')):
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
            if body.get('access') not in ('edit', 'view'):
                return 400, {}
            token = data['share']['token'] if data['share'] else f'canvas-{time.time_ns()}'
            data['share'] = {'token': token, 'access': body['access']}
            publish(data, '')
        elif method == 'DELETE':
            data['share'] = None
            publish(data, '')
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
        if body.get('parent') and not parent:
            return 404, {}
        if parent:
            parent['resolved'] = False
        item = dict({'x': 0, 'y': 0}, **body, key=f'c{time.time_ns()}', author='测试用户', mine=True, deletable=True,
                    resolved=False, createdAt=now(), replies=[])
        (parent['replies'] if parent else data['comments']).append(item)
        return 201, {'key': item['key']}
    if part == 'layout':
        if body.get('expectMode', layout['mode']) != layout['mode']:
            return 409, {}
        placed = {n['key']: [n['x'], n['y']] for n in nodes if n.get('x') is not None and n.get('y') is not None}
        if body.get('onlyUnplaced'):
            if placed.keys() & body.get('positions', {}).keys():
                return 409, {}
        elif 'expectPositions' in body and body['expectPositions'] != placed:
            return 409, {}
        if body.get('frames'):
            status, reply = patch_nodes(data, {'frames': body['frames']})
            if status != 200:
                return status, reply
        layout.update({k: body[k] for k in ('mode', 'viewport', 'layoutVersion') if k in body})
        for item in nodes:
            if body.get('clearPositions'):
                item.update(x=None, y=None)
            if item['key'] in body.get('positions', {}):
                item['x'], item['y'] = body['positions'][item['key']]
        return 204, None
    if part == 'nodes':
        if method == 'POST':
            for item in nodes:
                if body.get('generation') and item.get('generation', {}).get('key') == body['generation']:
                    return 200, item
                if body.get('asset') and item.get('upload', {}).get('output', {}).get('id') == body['asset']:
                    return 200, item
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
        if 'expect' in body:
            expected = body['expect']
            if set(expected.get('nodes', {})) != ids or not ids <= {item['key'] for item in nodes}:
                return 409, {}
            links = {}
            for item in nodes:
                if item['key'] in ids:
                    previous = expected['nodes'][item['key']]
                    if any(item.get(k) != v for k, v in previous.items()):
                        return 409, {}
                else:
                    linked = [i for i in item['inputs'] if i['node'] in ids]
                    if linked:
                        links[item['key']] = linked
            if links != expected.get('links', {}):
                return 409, {}
        saved = [n for n in nodes if n['key'] in ids]
        data['nodes'] = [n for n in nodes if n['key'] not in ids]
        affected = {n['key']: n['inputs'] for n in data['nodes'] if any(i['node'] in ids for i in n['inputs'])}
        data['removals'][token] = (saved, affected)
        data['removed'].extend(ids)
        for item in data['nodes']:
            item['inputs'] = [i for i in item['inputs'] if i['node'] not in ids]
        changed = [{k: n[k] for k in ('key', 'inputs', 'draft') if k in n} for n in data['nodes'] if n['key'] in affected]
        return 200, {'removal': token, 'removed': list(ids), 'changed': changed}
    if part.startswith('removals/') and part.endswith('/restore'):
        saved, affected = data['removals'].pop(part.split('/')[1], ([], {}))
        nodes.extend(saved)
        data['removed'] = [k for k in data['removed'] if not find(saved, k)]
        for item in nodes:
            if item['key'] in affected:
                item['inputs'] = affected[item['key']]
        changed = [{k: n[k] for k in ('key', 'inputs', 'draft') if k in n} for n in nodes if n['key'] in affected]
        return 200, {'nodes': saved, 'groups': data['groups'], 'changed': changed}
    if part == 'groups':
        if not body.get('members') or any(not (node := find(nodes, k)) or node['kind'] == 'draft' for k in body['members']):
            return 400, {}
        if body.get('key') and find(data['groups'], body['key']):
            return 409, {}
        order = max((g['sort'] for g in data['groups']), default=-1) + 1
        group = {'key': f'g{time.time_ns()}', 'hidden': False, 'color': order % 7}
        group.update(body)
        group.update(name=body.get('name') or f'Group {order + 1}', sort=order)
        data['groups'].append(group)
        return 201, group
    if part == 'frames':
        frame = dict(body)
        members = [find(nodes, key) for key in frame.pop('members', [])]
        if any(member is None for member in members):
            return 404, {}
        if find(data['frames'], frame['key']):
            return 409, {}
        for member in members:
            member['frame'] = frame['key']
        data['frames'].append(frame)
        return 201, frame
    if part.startswith('frames/') and method == 'DELETE':
        key = part.split('/')[1]
        if not find(data['frames'], key):
            return 404, {}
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


def shared_request(method, token, route, query, body, state, headers):
    libraries = [init(state), *state.get('workspace_boards', {}).values()]
    target = next(((db, d) for db in libraries for d in db['boards'] if d['share'] and d['share']['token'] == token), None)
    if not target:
        return 404, {}
    db, data = target
    access = data['share']['access']
    signed_in = 'sp_session=mock-session-token' in headers.get('Cookie', '')
    board = data['board']['key']
    prefix = f'boards/{board}/'
    readable = route in ('board', prefix + 'delta', prefix + 'live')
    if method == 'GET' and route.startswith('files/'):
        path = '/api/' + route
        if json.dumps(path) not in json.dumps(data['nodes']):
            return 404, {}
        return 200, lambda http: http.media(path)
    if access != 'edit' or not signed_in:
        if method != 'GET' or not readable:
            return 403, {}
    allowed = ('delta', 'live', 'presence', 'layout', 'nodes', 'nodes/batch', 'groups', 'frames', 'comments', 'removals')
    if route == 'board' and method == 'GET':
        route = 'projects/' + data['project']['slug']
    elif route.startswith(prefix):
        suffix = route[len(prefix):]
        if suffix not in allowed and not re.fullmatch(r'removals/[^/]+/restore|frames/[^/]+', suffix):
            return 403, {}
    elif not re.fullmatch(r'(comments|nodes|groups)/[^/]+|groups/[^/]+/members', route):
        return 403, {}
    scope = dict(state, canvas=dict(db, boards=[data]))
    code, result = handle_http(method, '/api/canvas/' + route, query, body, scope, headers)
    if callable(result) or not result:
        return code, result
    if code == 200 and readable:
        result = dict(result, access=access if signed_in else 'view', signIn=access == 'edit' and not signed_in)
    return code, json.loads(json.dumps(result).replace('/api/files/', f'/api/canvas/shared/{token}/files/'))


def handle_http(method, path, query, body, state, headers):
    if method == 'POST' and path in ('/api/uploads', '/api/uploads/extractions'):
        return upload_media(state, body, path.endswith('/extractions'))
    if shared := re.fullmatch(r'/api/canvas/shared/([a-zA-Z0-9_-]+)/(.+)', path):
        return shared_request(method, shared[1], shared[2], query, body, state, headers)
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
    if method == 'GET' and path == '/api/audio-models':
        return 200, [dict(id=op, name=name, operation=op, credits=6, unit=unit, minSeconds=1, maxSeconds=60,
                         voices=[dict(id='voice', name='旁白')] if op == 'speech' else [])
                     for op, name, unit in [('speech', '配音', 'characters'), ('music', '音乐', 'call'),
                                           ('effect', '音效', 'call'), ('dub', '视频配音', 'minute'), ('separate', '人声分离', 'minute')]]
    if method == 'GET' and re.fullmatch(r'/api/audio-models/[^/]+/voices/[^/]+/sample', path):
        return 200, lambda http: http.media('/api/files/tone.mp3')
    if method == 'GET' and path == '/api/video-edit-models':
        return 200, [dict(id=op, name=name, operation=op, tiers=[dict(key='standard', name='标准', credits=2)],
                         keepAudio=True, minAdded=1, maxAdded=10, directions=['before', 'after'])
                     for op, name in [('edit', '修改画面'), ('swap', '替换人物'), ('motion', '动作迁移'), ('extend', '续写')]]
    if method == 'POST' and path == '/api/refinements':
        return refine(init(state), body.get('_raw', b''))
    sending = re.fullmatch(r'/api/agent/projects/([^/]+)/canvas', path)
    post = path == '/api/generations' and method == 'POST'
    if method == 'GET' and (match := re.fullmatch(r'/api/generations/(canvasg[0-9]+)', path)):
        db = init(state)
        record = find([db['original'], *db['generated']], match[1])
        if not record:
            return 404, {}
        result = record.copy()
        if state.get('workspace'):
            mine = record != db['original']
            result['member'] = {'name': '测试用户' if mine else '小雨', 'self': mine}
        return 200, {'generation': result, 'credits': 108}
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
        if not key and body.get('source') and body.get('sources') and not body.get('finalize'):
            return marked_generation(db, body)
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
            if collection == 'nodes' and method == 'PUT' and part == 'content':
                asset = body['asset']
                upload = db.get('films', {}).get(asset)
                match = next(((g, i) for g in db['generated'] + [db['original']]
                              for i, out in enumerate(g['outputs']) if out['id'] == asset), None)
                if upload:
                    item.pop('generation', None)
                    item.update(kind='asset', upload=upload, chosen=0, versions=[])
                elif match:
                    current = item.get('generation', {}).get('key')
                    versions = item.get('versions', [])
                    next_key = match[0]['key']
                    if current in versions:
                        versions = [next_key if v == current else v for v in versions if v == current or v != next_key]
                    else:
                        versions = []
                    item.pop('upload', None)
                    item.update(kind='generation', generation=match[0], chosen=match[1], versions=versions if len(versions) > 1 else [])
                else:
                    return 404, {}
                changed = []
                for dependent in data['nodes']:
                    inputs = dependent['inputs']
                    if any(i['node'] == key for i in inputs):
                        refs = [dict(i, index=item['chosen']) if i['node'] == key else i for i in inputs if not (
                            i['node'] == key and upload and upload['kind'] == 'video' and i['role'] in ('start', 'end', 'ref'))]
                        dependent['inputs'] = refs
                        changed.append({'key': dependent['key'], 'inputs': refs})
                publish(data, client)
                return 200, {'node': item, 'changed': changed}
            if collection == 'groups' and method == 'PUT' and part == 'members':
                if 'expect' in body and sorted(item['members']) != sorted(body['expect']):
                    return 409, {}
                item['members'] = body['members']
                if not item['members']:
                    items.remove(item)
                publish(data, client)
                return (200, item) if item['members'] else (204, None)
            if collection == 'groups' and 'expectName' in body:
                if item['name'] != body.pop('expectName'):
                    return 409, {}
            if collection == 'nodes' and method == 'POST' and part == 'motion':
                code, result = motion_action(db, item, body)
                if code == 200:
                    publish(data, client)
                return code, result
            if collection == 'nodes' and method == 'POST' and part in ('describe', 'write', 'breakdown', 'expand'):
                result = script_action(db, data, item, part, body)
                publish(data, client)
                return 200, result
            if part == 'launch':
                if post:
                    expected = body['draft']['canvas']
                    if 'version' in expected and expected['version'] != item.get('generation', {}).get('key', ''):
                        return 400, {'message': '节点版本已更改'}
                    if 'inputs' in expected:
                        item['inputs'] = expected['inputs']
                result = launch(db, data['nodes'], item, body.get('draft'))
                publish(data, client)
                return 201, {'generation': result, 'credits': 108}
            if part == 'version':
                options = item['versions']
                if item['kind'] == 'text' and 'motionTexts' in db:
                    texts = db['motionTexts']
                    texts[item['output']] = item['text']
                    if method == 'DELETE' and len(options) > 1:
                        options.remove(item['output'])
                    next_version = body.get('generation', options[-1])
                    if next_version not in options or next_version not in texts:
                        return 409, {}
                    item.update(text=texts[next_version], output=next_version)
                    publish(data, client)
                    return 200, {'node': item, 'changed': []}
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
