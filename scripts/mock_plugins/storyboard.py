"""故事板区域的模拟数据：项目 sb1 的工作台（多种段落状态）、视频模型目录、报价、生成与段落、集的增删改。
数据形状取自站点 internal/agent/serialize.go、shot.go、segment.go。
"""
import copy
import re

PROJECT = 'sb1'
BIG = 'sb200'
SESSION = 'sbs'
CREATED = '2026-12-18T00:00:00Z'


def video_generation(key, number, file, poster, sound, duration, ratio='16:9', width=640, height=360):
    return {'id': number, 'key': key, 'kind': 'video', 'model': 'kling', 'prompt': [], 'refs': [], 'ratio': ratio, 'resolution': '1080p', 'sound': sound, 'duration': duration, 'title': '', 'credits': 0,
            'createdAt': CREATED, 'outputs': [{'id': 'o-' + key, 'kind': 'video', 'status': 'succeeded', 'image': '/api/files/' + poster, 'video': '/api/files/' + file, 'file': '/api/files/' + file, 'width': width, 'height': height,
                                              'favorite': False, 'refundedCredits': 0, 'credits': 0, 'storageBytes': 1}], 'agent': None}


def image_generation(key, number, file, width=640, height=360):
    return {'id': number, 'key': key, 'kind': 'image', 'model': 'gpt-image', 'prompt': [], 'refs': [], 'ratio': '16:9', 'resolution': '1080p', 'sound': False, 'title': '', 'credits': 0, 'createdAt': CREATED,
            'outputs': [{'id': 'o-' + key, 'kind': 'image', 'status': 'succeeded', 'image': '/api/files/' + file, 'file': '/api/files/' + file, 'width': width, 'height': height, 'favorite': False,
                         'refundedCredits': 0, 'credits': 0, 'storageBytes': 1}], 'agent': None}


def media(key, number, generation, adopted=False, status='ready', error=None, kind='video'):
    return {'key': key, 'kind': kind, 'number': number, 'generation': generation, 'output': 0, 'upload': None, 'prompt': '', 'adopted': adopted, 'status': status, 'error': error}


def shot(key, episode, number, name, seconds, prompt, assets, status='planned', medias=None, **extra):
    base = {'key': key, 'episode': episode, 'number': number, 'name': name, 'seconds': seconds, 'prompt': prompt, 'assets': assets, 'scene': '1', 'sceneStale': False, 'status': status, 'media': medias or []}
    base.update(extra)
    return base


def seed():
    return {
        'version': 5,
        'project': {'key': PROJECT, 'name': '故事板验证', 'ratio': '16:9', 'resolution': '1080p', 'imageModel': 'auto', 'videoModel': 'auto', 'style': '', 'assets': 3, 'covers': [], 'updatedAt': CREATED, 'version': 5,
                    'scriptVersion': 2, 'scriptConfirmedVersion': 2, 'scriptEdited': [], 'storyboardStale': True, 'segmentLocked': False, 'ownChannel': False},
        'script': {'body': '# 故事板验证', 'worldview': ''},
        'episodes': [{'key': 'e1', 'number': 1, 'title': '雨夜', 'synopsis': ''}, {'key': 'e2', 'number': 2, 'title': '霓虹街区的最后一班夜车与它的乘客', 'synopsis': '', 'ratio': '9:16'}, {'key': 'e3', 'number': 3, 'title': '', 'synopsis': ''}],
        'shots': [
            shot('s1', 'e1', 1, '城市夜景', 5, '场景：\n雨夜城市全景，缓慢推进，霓虹倒映在积水中。\n\n@[a1] 撑伞走过 @[a2]，"这雨什么时候停？" She says "Is it over?" and leaves.\n\n风格：\n电影感，冷色调。', ['a1', 'a2'],
                 medias=[media('m1', 1, 'gv1', adopted=True), media('m2', 2, 'gv2')]),
            shot('s2', 'e1', 2, '人物背影', 4, '林夏撑伞走过街口，背影。', ['a1'], medias=[media('m3', 1, 'gv1', status='pending')]),
            shot('s3', 'e1', 3, '街口失败', 6, '霓虹招牌特写。', [], medias=[media('m4', 1, 'gv1', status='failed', error='Upstream generation failed')]),
            shot('s4', 'e1', 4, '', 3, '', []),
            shot('s5', 'e1', 5, '已跳过', 6, '被跳过的段落。', ['a3'], status='skipped'),
            shot('s6', 'e1', 6, '文件缺失', 5, '原文件已被移除的段落。', ['a2'], medias=[media('m5', 1, 'gv-missing', adopted=True, status='missing')]),
            shot('s7', 'e1', 7, '无声视频与很长很长很长很长很长很长很长很长的段落名称', 4, '无声的采用版本。', ['a1', 'a3'], medias=[media('m6', 1, 'gv3', adopted=True)]),
            shot('s8', 'e2', 1, '竖屏镜头', 3, '竖屏的霓虹街。', ['a2'], medias=[media('m7', 1, 'gv4', adopted=True)]),
        ],
        'assets': [
            {'key': 'a1', 'kind': 'character', 'name': '林夏', 'description': '', 'tags': [], 'current': 1, 'versions': [{'key': 'va1', 'number': 1, 'generation': 'gi1', 'output': 0, 'status': 'ready'}]},
            {'key': 'a2', 'kind': 'scene', 'name': '旧城区街口', 'description': '', 'tags': [], 'current': 1, 'versions': [{'key': 'va2', 'number': 1, 'generation': 'gi2', 'output': 0, 'status': 'ready'}]},
            {'key': 'a3', 'kind': 'prop', 'name': '透明雨伞', 'description': '', 'tags': [], 'current': 0, 'versions': []},
        ],
        'generations': [
            video_generation('gv1', 1, 'sb-a.mp4', 'sb-a.jpg', True, 5),
            video_generation('gv2', 2, 'sb-b.mp4', 'sb-b.jpg', False, 4),
            video_generation('gv3', 3, 'sb-b.mp4', 'sb-b.jpg', False, 4),
            video_generation('gv4', 4, 'sb-c.mp4', 'sb-c.jpg', True, 3, ratio='9:16', width=360, height=640),
            image_generation('gi1', 11, 'img-a.png'),
            image_generation('gi2', 12, 'img-b.jpg'),
        ],
        'uploads': [], 'edits': [], 'exports': [],
        'sessions': [{'key': SESSION, 'title': '故事板', 'status': 'idle', 'updatedAt': CREATED}], 'credits': 120,
    }


def model(model_id, name, ratios, resolutions, reference=True, sound='optional', icon=None):
    capabilities = {'ratios': ratios, 'resolutions': resolutions, 'durations': [3, 4, 5, 6, 8, 10], 'maxReferences': 7, 'sound': sound}
    return {'id': model_id, 'kind': 'video', 'name': name, 'icon': icon, 'description': '', 'new': False, 'subscription': False, 'freeCredits': False, 'freeCategories': [], 'freeTiers': {}, 'default': False,
            'pricing': {r: 2 for r in resolutions}, 'inputPricing': {}, 'durationPricing': {}, 'referencePricing': {}, 'variablePrice': False, 'capabilities': capabilities,
            'capabilitiesByInput': {'reference': capabilities} if reference else {'text': capabilities}, 'imageToImage': False}


MODELS = [
    model('kling', 'Kling 2.6', ['16:9', '9:16', '1:1'], ['720p', '1080p'], icon={'url': '/api/files/icon-mono.svg', 'mono': True}),
    model('seedance', 'Seedance 1.5', ['16:9', '9:16', '4:3', '3:4'], ['480p', '720p', '1080p', '2K'], sound='on', icon={'url': '/api/files/icon-color.svg', 'mono': False}),
    model('veo', 'Veo 3', ['16:9', '9:16'], ['720p', '1080p'], reference=False),
    model('silent', 'Silent Model', ['16:9', '1:1'], ['720p'], sound='off'),
]


def big_seed():
    ws = seed()
    ws['project'].update({'key': BIG, 'name': '二百个段落', 'storyboardStale': False})
    ws['episodes'] = [{'key': 'e1', 'number': 1, 'title': '长集', 'synopsis': ''}]
    ws['shots'] = []
    for index in range(200):
        medias = [media('m%d' % index, 1, 'gv1', adopted=True)] if index % 3 == 0 else []
        ws['shots'].append(shot('s%d' % (index + 1), 'e1', index + 1, '段落 %d' % (index + 1), 4, '第 %d 个段落的提示词，@[a1] 在 @[a2]。' % (index + 1), ['a1'], medias=medias))
    return ws


def workspace(state, project=PROJECT):
    key = 'sb' if project == PROJECT else 'sb_big'

    if key not in state:
        state[key] = seed() if project == PROJECT else big_seed()
        state['sb_counter'] = 1000

    return state[key]


def bump(ws):
    ws['version'] += 1
    ws['project']['version'] = ws['version']


def renumber(items):
    for index, item in enumerate(items):
        item['number'] = index + 1


def episode_shots(ws, episode):
    return sorted([s for s in ws['shots'] if s['episode'] == episode], key=lambda s: s['number'])


def view(ws):
    data = copy.deepcopy(ws)
    data.pop('version', None)
    return data


def quote(ws, shot_item):
    if not shot_item['prompt']:
        return {'shot': shot_item['key'], 'credits': 0, 'sound': False, 'error': 'The segment has no prompt'}
    model_id = shot_item.get('videoModel') or ws['project']['videoModel']
    sound = model_id != 'silent'
    return {'shot': shot_item['key'], 'model': model_id if model_id != 'auto' else 'kling', 'modelName': 'Kling 2.6', 'credits': int(shot_item['seconds'] * 2), 'sound': sound}


def handle(method, path, query, body, state):
    ws = None

    if path == '/api/uploads' and method == 'GET':
        def upload(name, poster, video, width, height):
            output = {'id': name, 'kind': 'video', 'status': 'succeeded', 'image': '/api/files/' + poster, 'video': '/api/files/' + video, 'file': '/api/files/' + video, 'width': width, 'height': height,
                      'favorite': False, 'refundedCredits': 0, 'credits': 0, 'storageBytes': 1}
            return {'title': name, 'kind': 'video', 'createdAt': CREATED, 'output': output}
        return 200, [upload('lib-b', 'sb-b.jpg', 'sb-b.mp4', 640, 360), upload('lib-c', 'sb-c.jpg', 'sb-c.mp4', 360, 640), upload('lib-a', 'sb-a.jpg', 'sb-a.mp4', 640, 360)]

    if path == '/api/models' and method == 'GET':
        return 200, MODELS

    if path == '/api/agent/projects' and method == 'GET':
        return 200, [{'key': 'p1', 'name': '夜景短片', 'ratio': '16:9', 'resolution': '1080p', 'assets': 4, 'updatedAt': ''}, {'key': PROJECT, 'name': '故事板验证', 'ratio': '16:9', 'resolution': '1080p', 'assets': 3, 'updatedAt': CREATED}, {'key': BIG, 'name': '二百个段落', 'ratio': '16:9', 'resolution': '1080p', 'assets': 3, 'updatedAt': CREATED}]

    if path == f'/api/agent/sessions/{SESSION}/messages':
        if method == 'GET':
            return 200, {'session': {'key': SESSION, 'title': '故事板', 'status': 'idle'}, 'messages': state.get('sb_messages', []), 'hasMore': False}
        messages = state.setdefault('sb_messages', [])
        message = {'seq': len(messages) + 1, 'role': 'user', 'kind': 'text', 'createdAt': CREATED, 'content': {'text': body.get('text', '')}}
        messages.append(message)
        state.setdefault('sb_sent', []).append(body)
        return 201, message

    project = BIG if path.startswith(f'/api/agent/projects/{BIG}') else PROJECT

    if not (path.startswith(f'/api/agent/projects/{project}') or path.startswith('/api/agent/shots/') or path.startswith('/api/agent/episodes/')):
        return None

    ws = workspace(state, project)

    if path == f'/api/agent/projects/{project}' and method == 'GET':
        return 200, view(ws)

    if path == f'/api/agent/projects/{project}/version':
        return 200, {'version': ws['version'], 'credits': ws['credits']}

    if path == f'/api/agent/projects/{project}' and method == 'PATCH':
        ws['project'].update({k: v for k, v in body.items() if k in ('videoModel', 'ratio', 'resolution', 'segmentLocked', 'name')})
        bump(ws)
        return 200, {'key': project, 'name': ws['project']['name']}

    if path == f'/api/agent/projects/{project}/segments/quote':
        return 200, [quote(ws, s) for s in ws['shots'] if s['status'] != 'skipped']

    if path == f'/api/agent/projects/{project}/segments/generate' and method == 'POST':
        state.setdefault('sb_generated', []).append(body)
        for key in body.get('shots', []):
            for s in ws['shots']:
                if s['key'] == key:
                    s['media'] = [m for m in s['media'] if m['status'] != 'failed']
                    s['media'].append(media('mg' + key + str(len(s['media']) + 1), len(s['media']) + 1, 'gv1', status='pending'))
        bump(ws)
        return 200, {'session': SESSION}

    if path == f'/api/agent/projects/{project}/canvas' and method == 'POST':
        return 200, {'project': {'key': 'cv1', 'slug': 'cv1', 'name': '画布', 'board': 'b1'}, 'nodes': body.get('shots', []), 'created': len(body.get('shots', []))}

    if path == f'/api/agent/projects/{project}/episodes/insert' and method == 'POST':
        state['sb_counter'] += 1
        episode = {'key': 'e%d' % state['sb_counter'], 'number': body['index'] + 1, 'title': body.get('title', ''), 'synopsis': ''}
        ws['episodes'].insert(body['index'], episode)
        renumber(ws['episodes'])
        bump(ws)
        return 200, episode

    if path == f'/api/agent/projects/{project}/episodes/order' and method == 'PUT':
        order = body['keys']
        ws['episodes'].sort(key=lambda e: order.index(e['key']))
        renumber(ws['episodes'])
        bump(ws)
        return 200, None

    match = re.fullmatch(r'/api/agent/episodes/([^/]+)', path)
    if match and method == 'DELETE':
        key = match.group(1)
        ws['episodes'] = [e for e in ws['episodes'] if e['key'] != key]
        ws['shots'] = [s for s in ws['shots'] if s['episode'] != key]
        renumber(ws['episodes'])
        bump(ws)
        return 200, None

    match = re.fullmatch(r'/api/agent/episodes/([^/]+)/shots', path)
    if match and method == 'POST':
        episode = match.group(1)
        state['sb_counter'] += 1
        key = 's%d' % state['sb_counter']
        items = episode_shots(ws, episode)
        index = min(body.get('index', len(items)), len(items))
        created = shot(key, episode, index + 1, '', 4, '', [])
        items.insert(index, created)
        ws['shots'].append(created)
        renumber(items)
        bump(ws)
        return 200, {'key': key}

    match = re.fullmatch(r'/api/agent/episodes/([^/]+)/shots/order', path)
    if match and method == 'PUT':
        order = body['keys']
        for s in ws['shots']:
            if s['key'] in order:
                s['episode'] = match.group(1)
                s['number'] = order.index(s['key']) + 1
        bump(ws)
        return 200, None

    match = re.fullmatch(r'/api/agent/shots/([^/]+)', path)
    if match:
        target = next((s for s in ws['shots'] if s['key'] == match.group(1)), None)
        if target is None:
            return 404, {'message': 'not found'}
        if method == 'PATCH':
            if 'prompt' in body and len(body['prompt']) > 6000:
                return 400, {'message': 'Prompt too long'}
            target.update({k: v for k, v in body.items() if k in ('name', 'prompt', 'assets', 'seconds')})
            bump(ws)
            return 200, None
        if method == 'DELETE':
            if any(m['adopted'] for m in target['media']) and not state.get('sb_force_delete'):
                return 409, {'message': 'The segment has an adopted video'}
            ws['shots'].remove(target)
            renumber(episode_shots(ws, target['episode']))
            bump(ws)
            return 200, None

    match = re.fullmatch(r'/api/agent/shots/([^/]+)/settings', path)
    if match and method == 'PATCH':
        target = next((s for s in ws['shots'] if s['key'] == match.group(1)), None)
        if target is not None:
            target.update({k: v for k, v in body.items() if k in ('videoModel', 'resolution')})
            bump(ws)
        return 200, None

    match = re.fullmatch(r'/api/agent/shots/([^/]+)/media/([^/]+)/adopt', path)
    if match and method == 'PUT':
        target = next((s for s in ws['shots'] if s['key'] == match.group(1)), None)
        if target is not None:
            for m in target['media']:
                if m['kind'] == 'video':
                    m['adopted'] = m['key'] == match.group(2)
            bump(ws)
        return 200, None

    match = re.fullmatch(r'/api/agent/shots/([^/]+)/media', path)
    if match and method == 'POST':
        target = next((s for s in ws['shots'] if s['key'] == match.group(1)), None)
        if target is not None:
            for m in target['media']:
                m['adopted'] = False
            created = media('mu%d' % (len(target['media']) + 1), len(target['media']) + 1, 'gv2', adopted=True)
            target['media'].append(created)
            bump(ws)
            return 200, created
        return 404, {}

    return None
