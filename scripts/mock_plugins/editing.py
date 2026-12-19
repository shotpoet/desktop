"""剪辑阶段的模拟数据与接口：工作台（分集、段落、素材、方案）、方案的新建、保存（带版本冲突）、改名、删除，资源库上传列表与语音识别。
形状取自 shotpoet/internal/server 与 internal/agent/serialize.go。测试素材在 scripts/mock_files（v.mp4、silent.mp4、tone.mp3，用 ffmpeg lavfi 生成）。
GET /__mock/bump_edit/<key> 把方案的版本加一，用来触发保存冲突。"""
import copy, json, re

PROJECT = {'key': 'p1', 'name': '夜景短片', 'ratio': '16:9', 'resolution': '1080p', 'imageModel': 'auto', 'videoModel': 'auto', 'style': '', 'assets': 3, 'covers': [], 'updatedAt': '2026-12-18T00:00:00Z', 'version': 5, 'scriptVersion': 2, 'scriptConfirmedVersion': 1, 'scriptEdited': [], 'storyboardStale': False, 'segmentLocked': False, 'ownChannel': False}


def output(oid, kind, image, file, w, h, duration=0):
    return {'id': oid, 'kind': kind, 'status': 'succeeded', 'image': image, 'file': file, 'width': w, 'height': h, 'duration': duration, 'favorite': False, 'refundedCredits': 0, 'credits': 0, 'storageBytes': 1}


def generation(gid, key, kind, outputs, duration=0, sound=True):
    return {'id': gid, 'key': key, 'kind': kind, 'model': 'kling', 'prompt': [], 'refs': [], 'ratio': '16:9', 'resolution': '1080p', 'sound': sound, 'duration': duration, 'title': '', 'credits': 0, 'createdAt': '2026-12-18T00:00:00Z', 'outputs': outputs, 'agent': None}


GENERATIONS = [
    generation(1, 'g1', 'image', [output('o1', 'image', '/api/files/img-a.png', '/api/files/img-a.png', 640, 360)]),
    generation(2, 'g2', 'video', [output('o2', 'video', '/api/files/img-b.jpg', '/api/files/v.mp4', 640, 360, 8)], 8),
    generation(3, 'g3', 'image', [output('o3', 'image', '/api/files/img-c.png', '/api/files/img-c.png', 360, 640)]),
    generation(4, 'g4', 'video', [output('o4', 'video', '/api/files/img-a.png', '/api/files/silent.mp4', 640, 360, 6)], 6, False),
    generation(9, 'g9', 'image', [output('o9', 'image', '/api/files/missing.png', None, 100, 100)]),
]

UPLOADS = [
    {'title': 'ref', 'kind': 'image', 'createdAt': '2026-12-18T00:00:00Z', 'output': output('u1', 'image', '/api/files/img-b.jpg', '/api/files/img-b.jpg', 640, 360)},
    {'title': '夜景配乐', 'kind': 'audio', 'createdAt': '2026-12-18T00:00:00Z', 'output': output('u2', 'audio', None, '/api/files/tone.mp3', 0, 0, 12)},
    {'title': '街口片段', 'kind': 'video', 'createdAt': '2026-12-18T00:00:00Z', 'output': output('u3', 'video', '/api/files/img-c.png', '/api/files/v.mp4', 640, 360, 8)},
]

STYLE = {'font': 'sans', 'size': 0.075, 'weight': 700, 'color': '#ffffff', 'stroke': 0.06, 'strokeColor': '#000000', 'shadow': True, 'align': 'center', 'lineHeight': 1.2, 'width': 0.8}
CAPTION = {'font': 'sans', 'size': 0.04, 'weight': 700, 'color': '#ffffff', 'stroke': 0.08, 'strokeColor': '#000000', 'shadow': True, 'align': 'center', 'lineHeight': 1.2, 'width': 0.8}


def initial_edits():
    return [
        {'key': 'ed1', 'episode': 'e1', 'name': '方案 1', 'revision': 3, 'timeline': {'tracks': [
            {'key': 'tx', 'kind': 'text', 'items': [
                {'key': 't1', 'start': 1.5, 'duration': 2.5, 'text': '雨夜', 'style': STYLE, 'transform': {'x': 0, 'y': -0.26, 'scale': 1, 'rotation': 0}, 'animation': {'in': 'rise', 'out': 'fade', 'duration': 0.5}},
                {'key': 't2', 'start': 6, 'duration': 3, 'text': '霓虹', 'style': STYLE, 'transform': {'x': 0, 'y': 0, 'scale': 1, 'rotation': 0}}]},
            {'key': 'sub', 'kind': 'text', 'subtitles': True, 'items': [
                {'key': 'c1', 'start': 0.5, 'duration': 2, 'text': '这座城市从不睡觉。', 'subtitle': True, 'style': CAPTION, 'transform': {'x': 0, 'y': 0.34, 'scale': 1, 'rotation': 0}},
                {'key': 'c2', 'start': 2.5, 'duration': 2.5, 'text': '雨还在下。', 'subtitle': True, 'style': CAPTION, 'transform': {'x': 0, 'y': 0.34, 'scale': 1, 'rotation': 0}}]},
            {'key': 'ov', 'kind': 'video', 'items': [
                {'key': 'p1', 'upload': 'u1', 'start': 2, 'duration': 4, 'transform': {'x': 0.25, 'y': -0.25, 'scale': 0.4, 'rotation': 0},
                 'keyframes': {'x': [{'t': 0, 'v': 0.25}, {'t': 2, 'v': -0.25, 'ease': 'inOut'}]}, 'enter': {'kind': 'fade', 'duration': 0.5}}]},
            {'key': 'main', 'kind': 'video', 'main': True, 'items': [
                {'key': 'i1', 'shot': 's1', 'media': 'm1', 'transition': {'kind': 'fade', 'duration': 1}},
                {'key': 'i2', 'shot': 's2', 'media': 'm2', 'duration': 3, 'zoom': 1.2},
                {'key': 'i3', 'shot': 's4', 'media': 'm3', 'in': 0, 'out': 4, 'speed': 1.5}],
             'intro': {'kind': 'black', 'duration': 0.5}},
            {'key': 'au', 'kind': 'audio', 'items': [{'key': 'a1', 'upload': 'u2', 'start': 0, 'in': 0, 'out': 9, 'fadeOut': 1.5}]}]}},
        {'key': 'ed2', 'episode': 'e2', 'name': '霓虹合集', 'revision': 1, 'timeline': {'tracks': [{'key': 'main', 'kind': 'video', 'main': True, 'items': None}]}},
        {'key': 'ed3', 'episode': 'e1', 'name': '精简版', 'revision': 1, 'timeline': {'tracks': [{'key': 'main', 'kind': 'video', 'main': True, 'items': [{'key': 'j1', 'shot': 's1', 'media': 'm1'}]}]}},
    ]


def workspace(state):
    return {
        'project': PROJECT,
        'script': {'body': '# 夜景短片\n\n一个关于**雨夜**与霓虹的故事。', 'worldview': ''},
        'episodes': [{'key': 'e1', 'number': 1, 'title': '雨夜', 'synopsis': '林夏在雨夜追赶末班车。'}, {'key': 'e2', 'number': 2, 'title': '霓虹', 'synopsis': '她在霓虹街区发现线索。'}],
        'shots': [
            {'key': 's1', 'episode': 'e1', 'number': 1, 'name': '城市夜景', 'seconds': 5, 'prompt': '雨夜城市全景。\n林夏说：“今晚的雨真大。”\n她低声说：“快走吧。”', 'assets': [], 'status': 'planned', 'media': [{'key': 'm1', 'kind': 'video', 'number': 1, 'generation': 'g2', 'output': 0, 'adopted': True, 'status': 'ready'}]},
            {'key': 's2', 'episode': 'e1', 'number': 2, 'name': '人物背影', 'seconds': 4, 'prompt': '林夏撑伞走过街口，背影。', 'assets': [], 'status': 'planned', 'media': [{'key': 'm2', 'kind': 'image', 'number': 1, 'generation': 'g3', 'output': 0, 'status': 'ready'}]},
            {'key': 's4', 'episode': 'e1', 'number': 3, 'name': '霓虹倒影', 'seconds': 6, 'prompt': '霓虹倒映在积水里。', 'assets': [], 'status': 'planned', 'media': [{'key': 'm3', 'kind': 'video', 'number': 2, 'generation': 'g4', 'output': 0, 'adopted': True, 'status': 'ready'}]},
            {'key': 's3', 'episode': 'e2', 'number': 1, 'name': '', 'seconds': 6, 'prompt': '霓虹招牌特写。', 'assets': [], 'status': 'skipped', 'media': []}],
        'assets': [],
        'edits': state['edits'],
        'exports': [{'key': 'x1', 'episode': 'e1', 'edit': 'ed1', 'number': 1, 'name': '', 'status': 'done', 'resolution': '1080p', 'fps': 30}],
        'generations': GENERATIONS,
        'uploads': UPLOADS,
        'sessions': [{'key': 's1', 'title': '分镜讨论', 'status': 'idle', 'updatedAt': ''}],
        'credits': 120,
    }


def plan(edit):
    return {**copy.deepcopy(edit), 'transcription': None}


def find(state, key):
    return next((edit for edit in state['edits'] if edit['key'] == key), None)


def handle(method, path, query, body, state):
    if 'edits' not in state:
        state['edits'] = initial_edits()
        state['next'] = 10

    if method == 'GET' and path == '/api/agent/projects/p1':
        return 200, workspace(state)

    match = re.match(r'^/__mock/bump_edit/(\w+)$', path)
    if match:
        edit = find(state, match.group(1))
        edit['revision'] += 1
        return 200, {'revision': edit['revision']}

    if method == 'GET' and path == '/api/uploads':
        return 200, UPLOADS

    if method == 'GET' and path == '/api/agent/transcription':
        return 200, {'available': True, 'creditsPerMinute': 5, 'usable': 120}

    if method == 'POST' and re.match(r'^/api/agent/edits/\w+/transcribe$', path):
        return 200, {'key': 'tr1', 'credits': 3, 'balance': 117}

    if method == 'GET' and path == '/api/agent/transcriptions/tr1':
        return 200, {'key': 'tr1', 'status': 'done', 'credits': 3, 'refunded': 0, 'segments': [{'text': '今晚的雨真大。', 'start': 0.4, 'end': 2.1}, {'text': '快走吧。', 'start': 2.6, 'end': 3.8}]}

    if method == 'POST' and re.match(r'^/api/agent/transcriptions/\w+/applied$', path):
        return 200, {}

    if method == 'POST' and path == '/api/agent/projects/p1/edits':
        key = f"ed{state['next']}"
        state['next'] += 1
        edit = {'key': key, 'episode': body.get('episode', ''), 'name': body.get('name', ''), 'revision': 1,
                'timeline': body.get('timeline') or {'tracks': [{'key': 'main', 'kind': 'video', 'main': True, 'items': []}]}}
        state['edits'] = [item for item in state['edits'] if not (item['episode'] == edit['episode'] and not item['key'])] + [edit]
        return 201, plan(edit)

    match = re.match(r'^/api/agent/edits/(\w+)$', path)
    if match:
        edit = find(state, match.group(1))
        if edit is None:
            return 404, {'error': 'not found'}
        if method == 'PUT':
            if body.get('revision') is not None and body['revision'] != edit['revision']:
                return 409, {'error': 'The edit was changed elsewhere', 'edit': plan(edit)}
            edit['timeline'] = body['timeline']
            edit['revision'] += 1
            return 200, plan(edit)
        if method == 'PATCH':
            edit['name'] = body.get('name', edit['name'])
            edit['revision'] += 1
            return 200, plan(edit)
        if method == 'DELETE':
            state['edits'] = [item for item in state['edits'] if item['key'] != edit['key']]
            return 200, {}
    return None
