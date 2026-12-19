"""外框、起始页与项目管理的模拟数据：项目列表（含封面与更新时间）、新建与改名与删除、风格、技能、偏好、新建对话"""
import re, copy

COVER = lambda n, name, w, h: {'id': n, 'kind': 'image', 'status': 'succeeded', 'image': '/api/files/' + name, 'file': '/api/files/' + name, 'width': w, 'height': h, 'favorite': False, 'refundedCredits': 0, 'credits': 0}
A = COVER('c1', 'img-a.png', 640, 360)
B = COVER('c2', 'img-b.jpg', 640, 360)
C = COVER('c3', 'img-c.png', 360, 640)

BASIC = lambda key, name, ratio='16:9', res='1080p', assets=0: {'key': key, 'name': name, 'ratio': ratio, 'resolution': res, 'imageModel': 'auto', 'videoModel': 'auto', 'style': '', 'assets': assets, 'updatedAt': '2026-12-01T08:00:00Z', 'covers': []}

# 各区域模拟数据里的项目一并列出；pf 开头的是外框自己的展示数据（长名称、一至四张封面）
INITIAL = [
    dict(BASIC('p1', '夜景短片', assets=4), updatedAt='2026-12-18T08:00:00Z', covers=[A, B, C, A]),
    dict(BASIC('p2', '未命名项目'), updatedAt='2026-12-17T08:00:00Z'),
    dict(BASIC('pa', '资产演示', assets=8), updatedAt='2026-12-16T08:00:00Z', covers=[B, C]),
    dict(BASIC('px', '导出验证'), updatedAt='2026-12-15T08:00:00Z'),
    dict(BASIC('sb1', '故事板验证', assets=3), updatedAt='2026-12-14T08:00:00Z', covers=[A]),
    dict(BASIC('sb200', '二百个段落', assets=3), updatedAt='2026-12-13T08:00:00Z'),
    dict(BASIC('p4', '新剧本'), updatedAt='2026-12-12T08:00:00Z'),
    dict(BASIC('p5', '冲突项目'), updatedAt='2026-12-11T08:00:00Z'),
    dict(BASIC('p6', '空剧本'), updatedAt='2026-12-10T08:00:00Z'),
    dict(BASIC('pf1', '海边的少女与灯塔，一个名字特别特别长的项目用来测试省略', '9:16', '720p', 2), updatedAt='2026-12-09T08:00:00Z', covers=[A, B]),
    dict(BASIC('pf2', '三张封面', assets=3), updatedAt='2026-11-30T08:00:00Z', covers=[C, A, B]),
    dict(BASIC('pf3', '单张封面', assets=1), updatedAt='2026-10-01T08:00:00Z', covers=[B]),
]

STYLES = [
    {'key': 'st1', 'name': '电影感', 'category': 'live_action', 'cover': '/api/files/img-a.png'},
    {'key': 'st2', 'name': '赛博朋克', 'category': 'live_action', 'cover': '/api/files/img-c.png'},
    {'key': 'st3', 'name': '日系动漫', 'category': 'anime', 'cover': '/api/files/img-b.jpg'},
    {'key': 'st4', 'name': '吉卜力', 'category': 'anime', 'cover': '/api/files/img-a.png'},
    {'key': 'st5', 'name': '皮克斯', 'category': '3d', 'cover': '/api/files/img-c.png'},
    {'key': 'st6', 'name': '黏土', 'category': '3d', 'cover': ''},
]

SKILLS = [
    {'key': 'night', 'name': '夜景改写', 'description': '把已有镜头改写成夜景风格，保持人物与构图不变。'},
    {'key': 'trailer', 'name': '预告片', 'description': ''},
    {'key': 'sk1', 'name': '短剧', 'description': '把一个想法写成多集短剧并生成分镜'},
    {'key': 'sk2', 'name': '广告片', 'description': ''},
    {'key': 'sk3', 'name': '漫剧', 'description': '以漫画风格制作的连载短片'},
    {'key': 'sk4', 'name': 'MV', 'description': '按歌词与节奏生成画面'},
    {'key': 'sk5', 'name': '产品展示', 'description': '产品的特写与场景展示'},
    {'key': 'sk6', 'name': '科普动画', 'description': ''},
    {'key': 'sk7', 'name': '旅行 Vlog', 'description': ''},
]

PREFERENCES = [
    {'key': 'ratio', 'value': '16:9', 'project': {'key': 'p1', 'name': '夜景短片'}, 'createdAt': '2026-12-12T08:00:00Z'},
    {'key': 'style', 'value': '电影感', 'project': None, 'createdAt': '2026-12-01T08:00:00Z'},
    {'key': 'tone', 'value': '偏冷', 'project': {'key': 'p4', 'name': '海边的少女与灯塔'}, 'createdAt': '2026-11-20T08:00:00Z'},
]


def model(id, kind, name, description, price, new=False, subscription=False, default=False, refs=0, ratios=None, resolutions=None):
    caps = {'ratios': ratios or ['16:9', '9:16', '1:1', '4:3', '3:4'], 'resolutions': resolutions or (['1K', '2K'] if kind == 'image' else ['480p', '720p', '1080p']), 'maxReferences': refs, 'durations': [] if kind == 'image' else [5, 10], 'sound': 'off', 'qualities': []}
    by_input = {'image': dict(caps, maxReferences=refs)} if refs else {}
    return {'id': id, 'kind': kind, 'name': name, 'description': description, 'new': new, 'subscription': subscription, 'default': default, 'pricing': {r: price for r in caps['resolutions']}, 'capabilities': caps, 'capabilitiesByInput': by_input}


MODELS = [
    model('gpt-image', 'image', 'GPT Image', '擅长文字渲染与精确的指令遵循，适合海报、封面与信息图。', 12, default=True, refs=8),
    model('seedream', 'image', 'Seedream', '', 6),
    model('nano-banana', 'image', 'Nano Banana', '速度快，角色一致性好，适合分镜与角色设定。', 8, new=True, refs=14),
    model('kling', 'video', 'Kling', '动作自然，镜头运动稳定，支持首尾帧。', 5, default=True, refs=4),
    model('veo', 'video', 'Veo', '', 9),
    model('seedance', 'video', 'Seedance', '多镜头叙事，支持参考图与参考视频。', 7, subscription=True, new=True, refs=9),
]


def projects(state):
    if 'frame_projects' not in state:
        state['frame_projects'] = copy.deepcopy(INITIAL)
        state['frame_seq'] = 10
        state['frame_prefs'] = copy.deepcopy(PREFERENCES)
    return state['frame_projects']


def handle(method, path, query, body, state):
    items = projects(state)

    if path == '/api/_frame/fail':
        state['frame_fail'] = bool((query.get('on') or ['0'])[0] == '1')
        return 200, {}

    if path == '/api/agent/projects':
        if method == 'GET':
            if state.get('frame_fail'):
                return 500, {'message': 'failed'}
            return 200, items
        if method == 'POST':
            state['frame_seq'] += 1
            key = 'p%d' % state['frame_seq']
            item = {'key': key, 'name': (body or {}).get('name') or 'Untitled', 'ratio': '16:9', 'resolution': '1080p', 'imageModel': 'auto', 'videoModel': 'auto', 'style': '', 'assets': 0, 'updatedAt': '2026-12-19T08:00:00Z', 'covers': []}
            items.insert(0, item)
            state.setdefault('frame_made', set()).add(key)
            return 201, item

    m = re.fullmatch(r'/api/agent/projects/([^/]+)', path)
    if m:
        key = m.group(1)
        item = next((x for x in items if x['key'] == key), None)
        if method == 'PATCH' and item:
            for name in ('name', 'ratio', 'resolution', 'imageModel', 'videoModel', 'style'):
                if name in (body or {}):
                    item[name] = body[name]
            item['updatedAt'] = '2026-12-19T09:00:00Z'
            items.remove(item)
            items.insert(0, item)
            return 200, item
        if method == 'DELETE' and item:
            items.remove(item)
            return 200, {}
        if method == 'GET' and item and key in state.get('frame_made', ()):
            detail = dict(item)
            detail.update({'scriptVersion': 0, 'scriptConfirmedVersion': 0, 'version': 1, 'scriptEdited': [], 'storyboardStale': False, 'segmentLocked': False, 'ownChannel': False})
            return 200, {'project': detail, 'script': None, 'episodes': [], 'shots': [], 'assets': [], 'generations': [], 'uploads': [], 'edits': [], 'exports': [], 'sessions': state.get('frame_sessions', {}).get(key, []), 'credits': 120}

    m = re.fullmatch(r'/api/agent/projects/([^/]+)/sessions', path)
    if m and method == 'POST' and m.group(1) in state.get('frame_made', ()):
        key = m.group(1)
        sessions = state.setdefault('frame_sessions', {}).setdefault(key, [])
        session = {'key': 'ns%d' % (len(sessions) + 1) + key, 'title': (body or {}).get('title') or '', 'status': 'idle', 'step': '', 'pending': False, 'updatedAt': '2026-12-19T08:00:00Z'}
        sessions.insert(0, session)
        return 201, session

    m = re.fullmatch(r'/api/agent/projects/([^/]+)/version', path)
    if m and method == 'GET' and m.group(1) in state.get('frame_made', ()):
        return 200, {'version': 1, 'credits': 120}

    m = re.fullmatch(r'/api/agent/sessions/(ns[^/]+)/messages', path)
    if m:
        if method == 'POST':
            msg = {'seq': 1, 'role': 'user', 'kind': 'text', 'createdAt': '', 'content': {'text': (body or {}).get('text', '')}}
            state.setdefault('frame_messages', {})[m.group(1)] = [msg]
            return 201, msg
        if method == 'GET':
            sess = m.group(1)
            return 200, {'session': {'key': sess, 'title': '', 'status': 'idle'}, 'messages': state.get('frame_messages', {}).get(sess, []), 'hasMore': False}

    m = re.fullmatch(r'/api/assets/([^/]+)/share', path)
    if m:
        if method == 'GET':
            return 200, state.get('frame_share')
        if method == 'POST':
            state['frame_share'] = {'token': 'abc123xyz', 'createdAt': '2026-12-19T08:00:00Z', 'allowDownload': False}
            return 200, state['frame_share']
        if method == 'DELETE':
            state['frame_share'] = None
            return 200, {}

    if path == '/api/models' and method == 'GET':
        return 200, MODELS
    if path == '/api/agent/styles' and method == 'GET':
        return 200, STYLES
    if path == '/api/agent/skills' and method == 'GET':
        return 200, SKILLS
    if path == '/api/agent/preferences' and method == 'GET':
        return 200, state['frame_prefs']
    m = re.fullmatch(r'/api/agent/preferences/([^/]+)', path)
    if m and method == 'DELETE':
        state['frame_prefs'] = [x for x in state['frame_prefs'] if x['key'] != m.group(1)]
        return 200, {}

    return None
