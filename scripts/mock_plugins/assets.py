"""资产阶段的模拟数据：项目 `pa` 含各种版本、生成中、失败、文件已移除、本机缺失的资产，以及资产相关接口。
在项目列表里追加 `pa`；`/api/agent/projects/pa` 返回完整工作台，写接口改动 `state['assets']` 并递增版本号。"""
import time, datetime

PROJECTS = [
    {'key': 'p1', 'name': '夜景短片', 'ratio': '16:9', 'resolution': '1080p', 'assets': 4, 'updatedAt': ''},
    {'key': 'p2', 'name': '未命名项目'},
    {'key': 'pa', 'name': '资产演示', 'ratio': '16:9', 'resolution': '1080p', 'assets': 8, 'updatedAt': ''},
]

# 生成中的资产图按这个秒数后完成
GENERATE_SECONDS = 14


def iso(offset=0):
    return datetime.datetime.fromtimestamp(time.time() + offset, datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')


def ready(key, number, gen=None, out=0, upload=None, prompt='', source='agent', created='2026-12-18T08:00:00Z', status='ready'):
    version = {'key': key, 'number': number, 'prompt': prompt, 'source': source, 'status': status, 'createdAt': created}
    if gen: version.update({'generation': gen, 'output': out})
    if upload: version['upload'] = upload
    return version


PROMPT = '角色设定：\n林夏，二十多岁的年轻女性，短发，深色风衣。\n\n画面：\n正面半身像，神情警觉，背景为雨夜霓虹。\n\n风格：\n电影感写实，冷色调。'


def initial():
    started = iso(-15)
    return [
        {'key': 'a1', 'kind': 'character', 'name': '林夏', 'description': '二十多岁的年轻女性，短发，深色风衣，神情警觉。', 'tags': ['短发', '风衣', '警觉'], 'style': '电影感写实', 'medium': '数字绘画', 'layout': '正面半身', 'current': 2,
         'versions': [ready('v1', 1, 'g1', prompt=PROMPT, created='2026-12-17T08:00:00Z'), ready('v2', 2, 'g4', prompt=PROMPT + '\n\n补充：\n加强雨夜的湿润感。', created='2026-12-18T09:30:00Z'),
                      ready('v3', 3, upload='u1', prompt='', source='upload', created='2026-12-18T10:00:00Z')]},
        {'key': 'a2', 'kind': 'character', 'name': '老陈', 'description': '', 'tags': [], 'style': '', 'medium': '', 'layout': '', 'current': 0,
         'versions': [ready('v4', 1, 'g10', prompt='老陈，五十岁上下的修车师傅。', created=started, status='pending')]},
        {'key': 'a3', 'kind': 'character', 'name': '小夏', 'description': '林夏的妹妹，扎着马尾。', 'tags': ['马尾'], 'style': '', 'medium': '', 'layout': '', 'current': 1,
         'versions': [ready('v5', 1, 'g11', prompt='小夏', created='2026-12-18T07:00:00Z', status='failed')]},
        {'key': 'a4', 'kind': 'character', 'name': '阿杰', 'description': '', 'tags': [], 'style': '', 'medium': '', 'layout': '', 'current': 0, 'versions': []},
        {'key': 'a5', 'kind': 'character', 'name': '本机角色', 'description': '图片存放在本机、文件已找不到。', 'tags': ['本机'], 'style': '', 'medium': '', 'layout': '', 'current': 1,
         'versions': [ready('v6', 1, 'g12', prompt='本机生成', created='2026-12-18T06:00:00Z')]},
        {'key': 'a6', 'kind': 'scene', 'name': '旧城区街口', 'description': '湿漉漉的石板路，两侧是亮着霓虹的老式招牌。', 'tags': ['雨夜', '霓虹'], 'style': '赛博朋克', 'medium': '数字绘画', 'layout': '广角', 'current': 1,
         'versions': [ready('v7', 1, upload='u1', prompt='旧城区街口：\n湿漉漉的石板路。', source='upload', created='2026-12-18T05:00:00Z')]},
        {'key': 'a7', 'kind': 'scene', 'name': '已移除的场景', 'description': '云端文件已被删除。', 'tags': [], 'style': '', 'medium': '', 'layout': '', 'current': 1,
         'versions': [ready('v8', 1, 'g9', prompt='', created='2026-12-18T04:00:00Z')]},
        {'key': 'a8', 'kind': 'prop', 'name': '透明雨伞', 'description': '老旧的透明塑料伞，伞骨有些弯。', 'tags': ['塑料', '老旧'], 'style': '', 'medium': '', 'layout': '', 'current': 1,
         'versions': [ready('v9', 1, 'g3', prompt='透明雨伞', created='2026-12-18T03:00:00Z')]},
    ]


def out(oid, image, w, h, **extra):
    base = {'id': oid, 'kind': 'image', 'status': 'succeeded', 'image': image, 'file': image, 'width': w, 'height': h, 'favorite': False, 'refundedCredits': 0, 'credits': 0, 'storageBytes': 1}
    base.update(extra)
    return base


def gen(gid, key, outputs, model='gpt-image', kind='image'):
    return {'id': gid, 'key': key, 'kind': kind, 'model': model, 'prompt': [], 'refs': [], 'ratio': '1:1', 'resolution': '1080p', 'sound': False, 'title': '', 'credits': 0, 'createdAt': '2026-12-18T00:00:00Z', 'outputs': outputs, 'agent': None}


def generations(state):
    items = [
        gen(1, 'g1', [out('o1', '/api/files/img-a.png', 640, 360)]),
        gen(3, 'g3', [out('o3', '/api/files/img-c.png', 360, 640)]),
        gen(4, 'g4', [out('o4', '/api/files/img-b.jpg', 640, 360)]),
        gen(9, 'g9', [out('o9', '/api/files/missing.png', 100, 100, deletedAt='2026-12-18T00:00:00Z')]),
        gen(10, 'g10', [{'id': 'o10', 'kind': 'image', 'status': 'pending', 'favorite': False}]),
        gen(11, 'g11', [{'id': 'o11', 'kind': 'image', 'status': 'failed', 'error': 'The upstream model is busy', 'favorite': False}]),
        gen(12, 'g12', [out('o12', '/api/files/img-a.png', 640, 360, location='local')]),
    ]
    for item in state.get('extra_generations', []):
        items.append(item)
    return items


def settle(state):
    """生成中的版本到点后完成"""
    for asset in state['assets']:
        for version in asset['versions']:
            ends = state['pending'].get(version['key'])
            if version['status'] == 'pending' and ends and time.time() >= ends:
                version['status'] = 'ready'
                asset['current'] = version['number']
                state['version'] += 1


def init(state):
    if 'assets' in state:
        return
    state['assets'] = initial()
    state['version'] = 5
    state['pending'] = {}
    state['extra_generations'] = []
    state['counter'] = 100
    state['deleted'] = []


def workspace(state):
    settle(state)
    gens = generations(state)
    return {
        'project': {'key': 'pa', 'name': '资产演示', 'ratio': '16:9', 'resolution': '1080p', 'imageModel': 'auto', 'videoModel': 'auto', 'style': '', 'assets': len(state['assets']), 'covers': [], 'updatedAt': '2026-12-18T00:00:00Z', 'version': state['version'], 'scriptVersion': 2, 'scriptConfirmedVersion': 1, 'scriptEdited': [], 'storyboardStale': False, 'segmentLocked': False, 'ownChannel': False},
        'script': {'body': '# 夜景短片', 'worldview': ''},
        'episodes': [{'key': 'e1', 'number': 1, 'title': '雨夜', 'synopsis': ''}, {'key': 'e2', 'number': 2, 'title': '霓虹', 'synopsis': ''}, {'key': 'e3', 'number': 3, 'title': '黎明', 'synopsis': ''}],
        'shots': [
            {'key': 's1', 'episode': 'e1', 'number': 1, 'name': '街口', 'seconds': 5, 'prompt': '林夏走过 @旧城区街口', 'assets': ['a1', 'a6'], 'status': 'planned', 'media': []},
            {'key': 's2', 'episode': 'e2', 'number': 1, 'name': '背影', 'seconds': 4, 'prompt': '撑着透明雨伞的背影', 'assets': ['a1', 'a8'], 'status': 'planned', 'media': []},
            {'key': 's3', 'episode': 'e3', 'number': 1, 'name': '', 'seconds': 4, 'prompt': '', 'assets': ['a1'], 'status': 'planned', 'media': []},
            {'key': 's4', 'episode': 'e3', 'number': 2, 'name': '', 'seconds': 4, 'prompt': '', 'assets': ['a1', 'a3'], 'status': 'planned', 'media': []},
        ],
        'assets': state['assets'],
        'edits': [], 'exports': [],
        'generations': gens,
        'uploads': [{'title': 'ref', 'kind': 'image', 'createdAt': '2026-12-18T00:00:00Z', 'output': out('u1', '/api/files/img-b.jpg', 640, 360, title='ref')}],
        'sessions': [{'key': 's1', 'title': '分镜讨论', 'status': 'idle', 'updatedAt': ''}],
        'credits': state.get('credits', 120),
    }


def find(state, key):
    return next((a for a in state['assets'] if a['key'] == key), None)


def handle(method, path, query, body, state):
    init(state)
    body = body or {}
    if path == '/api/agent/projects' and method == 'GET':
        return 200, PROJECTS
    if path == '/api/agent/projects/pa' and method == 'GET':
        return 200, workspace(state)
    if path == '/api/agent/projects/pa/version':
        settle(state)
        return 200, {'version': state['version'], 'credits': state.get('credits', 120)}
    if path == '/api/generations' and method == 'GET':
        return 200, generations(state)
    if path == '/api/uploads' and method == 'GET':
        return 200, [{'title': 'ref', 'kind': 'image', 'createdAt': '2026-12-18T00:00:00Z', 'output': out('u1', '/api/files/img-b.jpg', 640, 360, title='ref')}]
    if path == '/api/agent/durations':
        return 200, {'gpt-image': 12000}
    if path == '/api/agent/projects/pa/assets/quote':
        quotes = []
        for asset in state['assets']:
            if asset['key'] == 'a3':
                quotes.append({'asset': 'a3', 'credits': 0, 'error': 'The selected model does not support this size'})
            else:
                quotes.append({'asset': asset['key'], 'model': 'gpt-image', 'modelName': 'GPT Image', 'credits': 8 if asset['key'] != 'a8' else 150})
        return 200, quotes
    if path == '/api/agent/projects/pa/assets' and method == 'POST':
        state['counter'] += 1
        kind = body.get('kind') or 'character'
        asset = {'key': f"an{state['counter']}", 'kind': kind, 'name': body.get('name') or {'character': '新角色', 'scene': '新场景', 'prop': '新道具'}[kind], 'description': '', 'tags': [], 'style': '', 'medium': '', 'layout': '', 'current': 0, 'versions': []}
        if body.get('library'):
            asset['current'] = 1
            asset['versions'].append(ready(f"nv{state['counter']}", 1, 'g4', source='library', created=iso()))
        state['assets'].append(asset)
        state['version'] += 1
        return 201, asset
    parts = path.split('/')
    if len(parts) >= 5 and parts[1:4] == ['api', 'agent', 'assets']:
        asset = find(state, parts[4])
        rest = parts[5:]
        if asset is None:
            return 404, {'message': 'Not Found'}
        if not rest and method == 'PATCH':
            for field in ('name', 'description', 'tags', 'style', 'medium', 'layout'):
                if field in body:
                    asset[field] = body[field]
            state['version'] += 1
            return 200, asset
        if not rest and method == 'DELETE':
            shots = [shot for shot in ('s1', 's2') if asset['key'] in ('a1', 'a6', 'a8')][:2]
            if query.get('dry'):
                return 200, {'shots': shots}
            state['assets'].remove(asset)
            state['version'] += 1
            return 200, None
        if rest == ['generate'] and method == 'POST':
            if body.get('expected') == 150:
                return 409, {'message': 'The price changed'}
            number = max([v['number'] for v in asset['versions']] or [0]) + 1
            state['counter'] += 1
            version = ready(f"gv{state['counter']}", number, 'g10', prompt='重新生成', created=iso(), status='pending')
            asset['versions'].append(version)
            state['pending'][version['key']] = time.time() + GENERATE_SECONDS
            state['version'] += 1
            return 200, {'session': 's1'}
        if rest == ['cancel'] and method == 'POST':
            pend = [v for v in asset['versions'] if v['status'] == 'pending']
            if asset['key'] == 'a2' and not body.get('unrefunded'):
                return 409, {'error': 'started', 'started': True}
            for v in pend:
                asset['versions'].remove(v)
            state['version'] += 1
            return 200, None
        if rest == ['versions'] and method == 'POST':
            number = max([v['number'] for v in asset['versions']] or [0]) + 1
            state['counter'] += 1
            version = ready(f"uv{state['counter']}", number, upload='u1', source='upload', created=iso())
            asset['versions'].append(version)
            asset['current'] = number
            state['version'] += 1
            return 201, version
        if len(rest) == 3 and rest[0] == 'versions' and rest[2] == 'current' and method == 'PUT':
            asset['current'] = int(rest[1])
            state['version'] += 1
            return 200, None
        if len(rest) == 2 and rest[0] == 'versions' and method == 'PATCH':
            version = next((v for v in asset['versions'] if v['number'] == int(rest[1])), None)
            if version is None:
                return 404, {'message': 'Not Found'}
            version['prompt'] = body.get('prompt', '')
            state['version'] += 1
            return 200, version
    return None
