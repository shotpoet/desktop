"""预览与导出的模拟数据（文件名以下划线开头，排在其他插件之前，项目列表在这里合并后追加 px）：项目 px（导出验证）带视频、图片、画中画、文字与音频，一个已导出的成片和一个失败的导出；
导出接口（POST /api/agent/edits/<key>/exports，上传与本机登记两种）、导出改名与导出状态。"""
import copy, json, re

STATE_KEY = 'export'


def out(id, kind, file, image=None, width=640, height=360, duration=0):
    return {'id': id, 'kind': kind, 'status': 'succeeded', 'image': image, 'file': file, 'width': width, 'height': height, 'duration': duration,
            'favorite': False, 'refundedCredits': 0, 'credits': 0, 'storageBytes': 1}


def gen(key, kind, outputs, duration=0):
    return {'id': 1, 'key': key, 'kind': kind, 'model': 'kling', 'prompt': [], 'refs': [], 'ratio': '16:9', 'resolution': '1080p', 'sound': True,
            'duration': duration, 'title': '', 'credits': 0, 'createdAt': '2026-12-18T00:00:00Z', 'outputs': outputs, 'agent': None}


TIMELINE = {'tracks': [
    {'key': 'ov', 'kind': 'video', 'items': [
        {'key': 'pip', 'upload': 'u-pip', 'start': 1.0, 'in': 0, 'out': 3, 'transform': {'x': 0.3, 'y': -0.28, 'scale': 0.4, 'rotation': 0}, 'enter': {'kind': 'fade', 'duration': 0.5}, 'exit': {'kind': 'fade', 'duration': 0.5}, 'fit': 'cover'}]},
    {'key': 'tx', 'kind': 'text', 'items': [
        {'key': 't1', 'start': 0.8, 'duration': 3.2, 'text': '雨夜', 'style': {'font': 'sans', 'size': 0.08, 'weight': 700, 'color': '#ffffff', 'stroke': 0.08, 'strokeColor': '#000000', 'shadow': True, 'align': 'center', 'lineHeight': 1.2, 'width': 0.8},
         'transform': {'x': 0, 'y': -0.3, 'scale': 1, 'rotation': 0}, 'animation': {'in': 'pop', 'out': 'fade', 'duration': 0.4}}]},
    {'key': 'sub', 'kind': 'text', 'subtitles': True, 'items': [
        {'key': 'c1', 'subtitle': True, 'start': 4.2, 'duration': 2.0, 'text': '她追了上去', 'style': {'font': 'sans', 'size': 0.05, 'weight': 600, 'color': '#ffffff', 'stroke': 0.1, 'strokeColor': '#000000', 'shadow': False, 'align': 'center', 'lineHeight': 1.2, 'width': 0.8},
         'transform': {'x': 0, 'y': 0.38, 'scale': 1, 'rotation': 0}}]},
    {'key': 'main', 'kind': 'video', 'main': True, 'intro': {'kind': 'black', 'duration': 0.6}, 'outro': {'kind': 'fade', 'duration': 0.6}, 'items': [
        {'key': 'i1', 'shot': 's1', 'media': 'm1', 'transition': {'kind': 'slideLeft', 'duration': 1}},
        {'key': 'i2', 'shot': 's2', 'media': 'm2', 'transition': {'kind': 'fade', 'duration': 0.8}, 'color': {'saturation': 0.4, 'temperature': 0.3, 'filter': 'vintage', 'strength': 0.6}},
        {'key': 'i3', 'shot': 's4', 'media': 'm4', 'duration': 3, 'zoom': 1.2}]},
    {'key': 'au', 'kind': 'audio', 'items': [{'key': 'a1', 'upload': 'u-music', 'start': 0, 'in': 0, 'out': 8, 'volume': 0.5, 'fadeOut': 1}]}]}


def workspace(state):
    exports = [
        {'key': 'x1', 'episode': 'e1', 'edit': 'edpx', 'number': 1, 'name': '夜景短片 v1', 'status': 'done', 'resolution': '1080p', 'fps': 30, 'upload': 'film-1', 'title': '夜景短片 v1.mp4', 'createdAt': '2026-12-18T00:00:00Z'},
        {'key': 'x2', 'episode': 'e1', 'edit': 'edpx', 'number': 2, 'name': '试导出', 'status': 'failed', 'error': 'x', 'resolution': '720p', 'fps': 24, 'createdAt': '2026-12-18T00:00:00Z'},
    ] + state.get('exports', [])
    uploads = [
        {'title': 'pip', 'kind': 'video', 'createdAt': '2026-12-18T00:00:00Z', 'output': out('u-pip', 'video', '/api/files/clip-c.mp4', None, 360, 640, 3)},
        {'title': 'music', 'kind': 'audio', 'createdAt': '2026-12-18T00:00:00Z', 'output': out('u-music', 'audio', '/api/files/music.mp3', None, 0, 0, 8)},
        {'title': 'film', 'kind': 'video', 'createdAt': '2026-12-18T00:00:00Z', 'output': out('film-1', 'video', '/api/files/film-1.mp4', '/api/files/poster-a.jpg', 640, 360, 4)},
    ] + [{'title': 'film', 'kind': 'video', 'createdAt': '2026-12-18T00:00:00Z', 'output': out(e['upload'], 'video', '/api/files/film-1.mp4', '/api/files/poster-a.jpg', 640, 360, 4)} for e in state.get('exports', [])]
    return {
        'project': {'key': 'px', 'name': '导出验证', 'ratio': '16:9', 'resolution': '1080p', 'imageModel': 'auto', 'videoModel': 'auto', 'style': '', 'assets': 0, 'covers': [], 'updatedAt': '2026-12-18T00:00:00Z', 'version': 5, 'scriptVersion': 1, 'scriptConfirmedVersion': 1, 'scriptEdited': [], 'storyboardStale': False, 'segmentLocked': False, 'ownChannel': False},
        'script': {'body': '# 导出验证', 'worldview': ''},
        'episodes': [{'key': 'e1', 'number': 1, 'title': '雨夜', 'synopsis': ''}],
        'shots': [
            {'key': 's1', 'episode': 'e1', 'number': 1, 'name': '城市夜景', 'seconds': 4, 'prompt': '', 'assets': [], 'status': 'planned', 'media': [{'key': 'm1', 'kind': 'video', 'number': 1, 'generation': 'g1', 'output': 0, 'adopted': True, 'status': 'ready'}]},
            {'key': 's2', 'episode': 'e1', 'number': 2, 'name': '人物背影', 'seconds': 4, 'prompt': '', 'assets': [], 'status': 'planned', 'media': [{'key': 'm2', 'kind': 'video', 'number': 1, 'generation': 'g2', 'output': 0, 'adopted': True, 'status': 'ready'}]},
            {'key': 's3', 'episode': 'e1', 'number': 3, 'name': '霓虹招牌', 'seconds': 5, 'prompt': '', 'assets': [], 'status': 'planned', 'media': [{'key': 'm3', 'kind': 'image', 'number': 1, 'generation': 'g3', 'output': 0, 'status': 'ready'}]},
            {'key': 's4', 'episode': 'e1', 'number': 4, 'name': '尾声', 'seconds': 3, 'prompt': '', 'assets': [], 'status': 'planned', 'media': [{'key': 'm4', 'kind': 'image', 'number': 1, 'generation': 'g3', 'output': 0, 'adopted': True, 'status': 'ready'}]},
        ],
        'assets': [],
        'edits': [{'key': 'edpx', 'episode': 'e1', 'name': '方案 1', 'revision': state.get('revision', 3), 'timeline': state.get('timeline', TIMELINE)}],
        'exports': exports,
        'generations': [
            gen('g1', 'video', [out('ov1', 'video', '/api/files/clip-a.mp4', '/api/files/poster-a.jpg', 640, 360, 4)], 4),
            gen('g2', 'video', [out('ov2', 'video', '/api/files/clip-b.mp4', '/api/files/img-a.png', 640, 360, 4)], 4),
            gen('g3', 'image', [out('og3', 'image', '/api/files/img-a.png', '/api/files/img-a.png', 640, 360)]),
        ],
        'uploads': uploads,
        'sessions': [{'key': 's1', 'title': '导出讨论', 'status': 'idle', 'updatedAt': ''}],
        'credits': 120,
    }


def record(state, edit, form_text):
    number = 3 + len(state.get('exports', []))
    key = 'x%d' % number
    item = {'key': key, 'episode': 'e1', 'edit': edit, 'number': number, 'name': '夜景短片 v%d' % number, 'status': 'done', 'resolution': '1080p', 'fps': 30,
            'upload': 'film-v%d' % number, 'title': '夜景短片 v%d.mp4' % number, 'createdAt': '2026-12-19T00:00:00Z'}
    state.setdefault('exports', []).append(item)
    return item


def handle(method, path, query, body, state):
    s = state.setdefault(STATE_KEY, {})
    if method == 'GET' and path == '/mock/export-reject':
        s['reject'] = query.get('on', ['1'])[0] == '1'
        return 200, {'reject': s['reject']}
    if method == 'GET' and path == '/api/agent/projects':
        import sys
        others = [module for module in getattr(sys.modules.get('__main__'), 'PLUGINS', []) if module.handle is not handle]
        base = None
        for module in others:
            result = module.handle(method, path, query, body, state)
            if result is not None:
                base = result[1]
                break
        if base is None:
            base = [{'key': 'p1', 'name': '夜景短片', 'ratio': '16:9', 'resolution': '1080p', 'assets': 4, 'updatedAt': ''}, {'key': 'p2', 'name': '未命名项目'}]
        return 200, list(base) + [{'key': 'px', 'name': '导出验证', 'ratio': '16:9', 'resolution': '1080p', 'assets': 0, 'updatedAt': ''}]
    m = re.fullmatch(r'/api/agent/edits/edpx', path)
    if m and method in ('PUT', 'PATCH'):
        if method == 'PUT' and isinstance(body, dict) and 'timeline' in body:
            s['timeline'] = body['timeline']
        s['revision'] = s.get('revision', 3) + 1
        return 200, {'key': 'edpx', 'episode': 'e1', 'name': '方案 1', 'revision': s['revision'], 'timeline': s.get('timeline', TIMELINE), 'transcription': None}
    if method == 'GET' and path == '/api/agent/projects/px':
        return 200, workspace(s)
    if method == 'GET' and path == '/api/agent/projects/px/version':
        return 200, {'version': 5 + len(s.get('exports', [])), 'credits': 120}
    if method == 'GET' and path == '/api/uploads':
        return None
    if method == 'GET' and path == '/api/agent/sessions/s1/messages' and False:
        return None
    m = re.fullmatch(r'/api/agent/edits/([^/]+)/exports', path)
    if method == 'POST' and m:
        raw = body.get('_raw', b'') if isinstance(body, dict) else b''
        if b'name="local"' in raw and b'name="clientKey"' in raw:
            key = re.search(rb'name="clientKey"\r\n\r\n([^\r]+)', raw)
            for e in s.get('exports', []):
                if key and e.get('clientKey') == key.group(1).decode():
                    return 200, e
        item = record(s, m.group(1), '')
        if b'name="clientKey"' in raw:
            k = re.search(rb'name="clientKey"\r\n\r\n([^\r]+)', raw)
            item['clientKey'] = k.group(1).decode() if k else ''
        if s.get('reject'):
            s['exports'].pop()
            return 400, {'message': 'Export rejected'}
        return 201, item
    m = re.fullmatch(r'/api/agent/exports/([^/]+)', path)
    if method == 'PATCH' and m:
        name = body.get('name', '') if isinstance(body, dict) else ''
        if name == 'fail':
            return 400, {'message': 'Name is invalid'}
        for e in s.get('exports', []):
            if e['key'] == m.group(1):
                e['name'] = name
                return 200, e
        return 200, {'key': m.group(1), 'name': name, 'status': 'done'}
    return None
