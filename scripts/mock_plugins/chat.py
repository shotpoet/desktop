"""对话栏的模拟数据与接口：多个对话覆盖各种消息、卡片与状态，动作（作答、确认、执行计划、重试、回退、编辑重发、重命名、删除）会改写状态。
对话：
  s1 分镜讨论   空闲，历史消息含文本、思考、操作记录、待办、事件、问答/确认/计划/结果卡的已处理状态，用户消息带引用、附件与技能
  s2 问答卡     等待用户，一张三题的问答卡（带偏好预选）
  s3 计划卡     等待用户，待执行的计划卡（失败项、本机项、可调声音的视频项）
  s4 运行中     Agent 工作中，步骤 writing_script，带待办卡与执行中的计划卡
  s5 结果卡     等待用户，剧本确认卡与结果组卡（成功、失败、评审不通过）
  s6 长对话     200 条消息，测向上翻页与回到底部
  s7 空对话     没有消息
"""
import copy
import re
import time

SESSION_FIELDS = ('key', 'title', 'status', 'step', 'pending', 'updatedAt', 'rewinds')
import datetime


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')


NOW = now()


def text(seq, role, body, **extra):
    content = {'text': body}
    content.update(extra)
    return {'seq': seq, 'role': role, 'kind': 'text', 'createdAt': now(), 'content': content}


def card(seq, kind, content, role='agent'):
    return {'seq': seq, 'role': role, 'kind': kind, 'createdAt': now(), 'content': content}


def plan_item(key, name, **extra):
    item = {'key': key, 'name': name, 'kind': 'image', 'target': {'asset': 'a1'}, 'model': 'gpt-image', 'modelName': 'GPT Image', 'auto': False, 'ratio': '1:1', 'resolution': '1K',
            'refs': [], 'credits': 12, 'reason': '', 'selected': True, 'dependsOn': [], 'status': 'pending', 'attempts': 0}
    item.update(extra)
    return item


def build():
    sessions = {}

    def add(key, title, status='idle', step='', messages=None, pending=False):
        sessions[key] = {'key': key, 'title': title, 'status': status, 'step': step, 'pending': pending, 'updatedAt': NOW, 'rewinds': 0, 'messages': messages or []}

    s1 = [
        text(1, 'user', '帮我把第 3 集的分镜改成**夜景**，参考 @林夏 的造型，用上传的 `ref-02.png`。', mentions=[{'asset': 'a1'}], files=['img-a.png'], skill={'key': 'night', 'name': '夜景改写'}, checkpoint='c1'),
        card(2, 'thought', {'text': '先读取第 3 集的分镜与资产，确认哪些镜头需要改成夜景。'}),
        card(3, 'operation', {'text': 'Updated script', 'target': {'kind': 'script', 'key': 'p1'}, 'delta': 128}),
        card(4, 'operation', {'text': 'Created 2 shots, Updated 1 shot in EP01', 'target': {'kind': 'shot', 'key': 's1'}, 'targets': [{'kind': 'shot', 'key': 's1'}, {'kind': 'shot', 'key': 's2'}]}),
        card(5, 'operation', {'text': 'Added 3 assets', 'target': {'kind': 'asset', 'key': 'a1'}, 'targets': [{'kind': 'asset', 'key': 'a1'}, {'kind': 'asset', 'key': 'a2'}]}),
        card(6, 'todo', {'items': [{'title': '改写镜头 1', 'status': 'completed'}, {'title': '改写镜头 2', 'status': 'completed'}, {'title': '生成分镜图', 'status': 'completed'}]}),
        text(7, 'agent', '已更新分镜：\n\n1. 镜头 1：城市夜景，推进\n2. 镜头 2：人物背影\n3. 镜头 3：霓虹倒影\n\n| 镜头 | 时长 |\n| --- | --- |\n| 1 | 5s |\n| 2 | 4s |\n\n```python\nprint("night")\n```\n\n详见[文档](https://shotpoet.ai)。日本語：夜景に変更しました。'),
        card(8, 'event', {'text': 'The user added episode 3'}, role='event'),
        card(9, 'event', {'text': 'The user edited the asset "x"', 'edit': True}, role='event'),
        card(10, 'question', {'key': 'q-old', 'status': 'answered', 'stage': 'storyboard', 'questions': [{'key': 'a', 'question': '夜景的色调偏冷还是偏暖？', 'options': [{'label': '偏冷'}, {'label': '偏暖'}]}, {'key': 'b', 'question': '是否加入雨？', 'options': [{'label': '是'}, {'label': '否'}]}], 'answers': {'a': '偏冷', 'b': ''}}),
        card(11, 'confirmation', {'key': 'cf-old', 'status': 'confirmed', 'target': 'script', 'note': '剧本已按夜景改写。'}),
        card(12, 'plan', {'key': 'pl-old', 'status': 'done', 'stage': 'assets', 'note': '生成资产图', 'total': 36, 'balance': 120, 'usable': 120, 'items': [
            plan_item('i1', '林夏', status='succeeded', media='m2'), plan_item('i2', '旧城区街口', status='failed', error='Upstream timed out', target={'asset': 'a2'}), plan_item('i3', '雨伞', status='skipped', target={'asset': 'a3'})],
            'summary': {'succeeded': 1, 'failed': 1, 'skipped': 1, 'planned': 36, 'charged': 24, 'refunded': 12, 'balance': 96}}),
        card(13, 'results', {'key': 'rs-old', 'status': 'confirmed', 'plan': 'pl-old', 'items': [{'key': 'i1', 'target': {'asset': 'a1'}, 'media': 'm2', 'adopted': True, 'status': 'succeeded'}]}),
        card(14, 'plan', {'key': 'pl-no', 'status': 'declined', 'stage': 'video', 'note': '', 'total': 0, 'balance': 96, 'usable': 96, 'reason': '先不生成视频', 'items': [plan_item('v1', '镜头 1', kind='video', target={'shot': 's1'})]}),
        card(15, 'plan', {'key': 'pl-wd', 'status': 'declined', 'withdrawn': True, 'stage': 'video', 'note': '', 'total': 0, 'balance': 96, 'usable': 96, 'reason': '参数有误，重新规划', 'items': [plan_item('v1', '镜头 1', kind='video', target={'shot': 's1'})]}),
        card(16, 'confirmation', {'key': 'cf-no', 'status': 'declined', 'target': 'script', 'note': '', 'reason': '结尾太仓促'}),
        card(17, 'results', {'key': 'rs-ch', 'status': 'changes', 'plan': 'pl-old', 'items': []}),
        text(18, 'user', '再长一点', results='rs-ch'),
        text(19, 'agent', '好的，我会把结尾延长。'),
    ]
    add('s1', '分镜讨论', messages=s1)

    add('s2', '问答卡', 'waiting', pending=True, messages=[
        text(1, 'user', '做一个雨夜短片', checkpoint='c1'),
        card(2, 'question', {'key': 'q1', 'status': 'open', 'stage': 'script', 'questions': [
            {'key': 'a', 'question': '夜景的色调偏冷还是偏暖？', 'options': [{'label': '偏冷', 'preferred': {'project': ''}}, {'label': '偏暖'}]},
            {'key': 'b', 'question': '片长大约多少？', 'options': [{'label': '30 秒'}, {'label': '1 分钟', 'preferred': {'project': '夜景短片'}}, {'label': '3 分钟以上，需要分成多集'}]},
            {'key': 'c', 'question': '主角性别？', 'options': [{'label': '女'}, {'label': '男'}]}]}),
    ])

    add('s3', '计划卡', 'waiting', pending=True, messages=[
        text(1, 'user', '生成角色图和镜头视频', checkpoint='c1'),
        card(2, 'plan', {'key': 'pl1', 'status': 'pending', 'stage': 'storyboard', 'note': '先生成角色图，再生成两段镜头视频。', 'total': 96, 'balance': 120, 'usable': 120, 'items': [
            plan_item('it1', '林夏', reason='主角的造型图', target={'asset': 'a1'}),
            plan_item('it2', '旧城区街口', target={'asset': 'a2'}, credits=12, status='failed', error='Upstream timed out'),
            plan_item('it3', '镜头 1', kind='video', target={'shot': 's1'}, model='kling', modelName='Kling', ratio='16:9', resolution='1080p', duration=5, credits=48, sound=True, muted=False, dependsOn=['it1']),
            plan_item('it4', '镜头 2', kind='video', target={'shot': 's2'}, model='kling', modelName='Kling', ratio='16:9', resolution='1080p', duration=4, credits=0, local=True, cost=0.42, sound=False, muted=False),
            plan_item('it5', '透明雨伞', target={'asset': 'a3'}, selected=False, credits=12)]}),
    ])

    add('s4', '运行中', 'running', 'writing_script', messages=[
        text(1, 'user', '把剧本写完整', checkpoint='c1'),
        card(2, 'thought', {'text': '先梳理故事线。'}),
        card(3, 'operation', {'text': 'Updated script', 'target': {'kind': 'script', 'key': 'p1'}, 'delta': -40}),
        card(4, 'todo', {'items': [{'title': '梳理故事线', 'status': 'completed'}, {'title': '写第一场', 'status': 'in_progress'}, {'title': '写第二场', 'status': 'pending'}]}),
        card(5, 'plan', {'key': 'plr', 'status': 'running', 'stage': 'assets', 'note': '', 'total': 36, 'balance': 84, 'usable': 84, 'items': [
            plan_item('r1', '林夏', status='succeeded', media='m2', target={'asset': 'a1'}), plan_item('r2', '旧城区街口', status='running', target={'asset': 'a2'}),
            plan_item('r3', '雨伞', status='waiting', target={'asset': 'a3'}), plan_item('r4', '镜头 1', kind='video', status='failed', error='Content policy', target={'shot': 's1'}, model='kling', modelName='Kling', ratio='16:9', resolution='1080p', duration=5)]}),
    ])

    add('s5', '结果卡', 'waiting', pending=True, messages=[
        text(1, 'user', '生成角色图', checkpoint='c1'),
        card(2, 'confirmation', {'key': 'cf1', 'status': 'open', 'target': 'script', 'note': '剧本已写好，请确认。'}),
        card(3, 'plan', {'key': 'pl5', 'status': 'done', 'stage': 'assets', 'note': '', 'total': 48, 'balance': 72, 'usable': 72, 'items': [
            plan_item('x1', '林夏', status='succeeded', media='m2', target={'asset': 'a1'}), plan_item('x2', '林夏', status='succeeded', media='m1', target={'asset': 'a1'}),
            plan_item('x3', '旧城区街口', status='failed', error='Upstream timed out', target={'asset': 'a2'}, credits=12), plan_item('x4', '镜头 2', kind='video', status='succeeded', media='m1', target={'shot': 's2'}, model='kling', modelName='Kling', ratio='16:9', resolution='1080p', duration=4, credits=24)],
            'summary': {'succeeded': 3, 'failed': 1, 'skipped': 0, 'planned': 48, 'charged': 48, 'refunded': 0, 'balance': 72}}),
        card(4, 'results', {'key': 'rs5', 'status': 'open', 'plan': 'pl5', 'note': '生成了三个结果，其中一项失败。', 'items': [
            {'key': 'x1', 'target': {'asset': 'a1'}, 'media': 'm2', 'adopted': True, 'status': 'succeeded', 'review': {'verdict': 'pass', 'reason': ''}},
            {'key': 'x2', 'target': {'asset': 'a1'}, 'media': 'm1', 'adopted': False, 'status': 'succeeded', 'review': {'verdict': 'fail', 'reason': '人物比例与参考图不一致'}},
            {'key': 'x3', 'target': {'asset': 'a2'}, 'media': '', 'adopted': False, 'status': 'failed', 'error': 'Upstream timed out', 'refunded': 12},
            {'key': 'x4', 'target': {'shot': 's2'}, 'media': 'm1', 'adopted': True, 'status': 'succeeded'}]}),
    ])

    long = []
    seq = 1
    for index in range(100):
        long.append(text(seq, 'user', f'第 {index + 1} 个问题', checkpoint=f'c{index}'))
        seq += 1
        long.append(text(seq, 'agent', f'第 {index + 1} 个回答：这是一段用来撑出滚动高度的文字。'))
        seq += 1
    add('s6', '长对话', messages=long)
    add('s7', '空对话', messages=[])
    return sessions


def view(state):
    return state.setdefault('chat', {'sessions': build(), 'order': ['s1', 's2', 's3', 's4', 's5', 's6', 's7'], 'polls': {}, 'created': 7, 'sent': []})


def item(session):
    return {key: session[key] for key in SESSION_FIELDS}


def find_card(chat, kind, key):
    for session in chat['sessions'].values():
        for message in session['messages']:
            if message['kind'] == kind and message['content'].get('key') == key:
                return session, message
    return None, None


def refresh_status(session):
    """等待用户的对话在没有待处理的卡片后回到空闲"""
    if session['status'] != 'waiting':
        return
    for message in session['messages']:
        content = message['content']
        if message['kind'] in ('question', 'confirmation', 'results') and content.get('status') == 'open':
            return
        if message['kind'] == 'plan' and content.get('status') in ('pending', 'running'):
            return
    session['status'] = 'idle'
    session['pending'] = False


def reply_later(chat, session):
    session['status'] = 'running'
    session['step'] = 'thinking'
    chat['polls'][session['key']] = 3


def tick(chat, session):
    """运行中的对话每次被轮询前进一步：步骤变化，几次后 Agent 回复并回到空闲"""
    count = chat['polls'].get(session['key'])
    if count is None or session['key'] == 's4':
        return
    chat['polls'][session['key']] = count - 1
    if count == 2:
        session['step'] = 'writing_script'
    if count <= 0:
        del chat['polls'][session['key']]
        last = [m for m in session['messages'] if m['role'] == 'user' and m['kind'] == 'text'][-1:]
        body = last[0]['content']['text'] if last else ''
        seq = session['messages'][-1]['seq'] + 1 if session['messages'] else 1
        session['messages'].append(text(seq, 'agent', f'收到：**{body}**'))
        session['status'] = 'idle'
        session['step'] = ''


def after(method, path, query, body, state, result):
    """在基础处理的结果上补数据：工作台里的对话列表与资产版本的标识"""
    if method == 'GET' and path == '/api/agent/projects/p1' and result and result[0] == 200:
        chat = view(state)
        data = copy.deepcopy(result[1])
        data['sessions'] = [item(chat['sessions'][key]) for key in chat['order'] if key in chat['sessions']]
        for asset in data.get('assets') or []:
            for version in asset.get('versions') or []:
                version.setdefault('key', f"{asset['key']}v{version['number']}")
        return result[0], data
    return result


def handle(method, path, query, body, state):
    chat = view(state)
    sessions = chat['sessions']

    if method == 'GET' and path == '/api/uploads':
        def upload(id, title, kind, image, file):
            return {'title': title, 'kind': kind, 'createdAt': '2026-12-18T00:00:00Z',
                    'output': {'id': id, 'title': title, 'kind': kind, 'status': 'succeeded', 'image': image, 'file': file, 'width': 640, 'height': 360}}
        return 200, [upload('img-a.png', '街景参考', 'image', '/api/files/img-a.png', '/api/files/img-a.png'), upload('img-b.jpg', '人物参考', 'image', '/api/files/img-b.jpg', '/api/files/img-b.jpg'),
                     upload('img-c.png', '竖版参考', 'image', '/api/files/img-c.png', '/api/files/img-c.png'), upload('clip.mp4', '镜头草稿', 'video', '/api/files/img-b.jpg', '/api/files/v.mp4')]

    if method == 'GET' and path == '/api/models':
        def model(id, kind, name, default=False):
            return {'id': id, 'kind': kind, 'name': name, 'default': default, 'pricing': {'1K': 12}, 'capabilities': {'ratios': ['1:1', '16:9'], 'resolutions': ['1K']}}
        return 200, [model('gpt-image', 'image', 'GPT Image', True), model('seedream', 'image', 'Seedream'), model('nano-banana', 'image', 'Nano Banana'),
                     model('kling', 'video', 'Kling', True), model('veo', 'video', 'Veo'), model('seedance', 'video', 'Seedance')]

    if method == 'GET' and path == '/api/agent/skills':
        return 200, [{'key': 'night', 'name': '夜景改写', 'description': '把已有镜头改写成夜景风格，保持人物与构图不变。'}, {'key': 'trailer', 'name': '预告片', 'description': ''}]

    m = re.fullmatch(r'/api/agent/projects/([^/]+)/sessions', path)
    if m and method == 'POST':
        chat['created'] += 1
        key = f"s{chat['created']}"
        sessions[key] = {'key': key, 'title': (body or {}).get('title', ''), 'status': 'idle', 'step': '', 'pending': False, 'updatedAt': NOW, 'rewinds': 0, 'messages': []}
        chat['order'].insert(0, key)
        return 201, item(sessions[key])

    m = re.fullmatch(r'/api/agent/sessions/([^/]+)', path)
    if m and m.group(1) in sessions:
        session = sessions[m.group(1)]
        if method == 'PATCH':
            session['title'] = body.get('title', session['title'])
            return 200, item(session)
        if method == 'DELETE':
            del sessions[session['key']]
            chat['order'].remove(session['key'])
            return 204, None

    m = re.fullmatch(r'/api/agent/sessions/([^/]+)/(messages|stop|rewind)', path)
    if m and m.group(1) in sessions:
        session = sessions[m.group(1)]
        action = m.group(2)
        messages = session['messages']
        if action == 'messages' and method == 'GET':
            after_seq = int((query.get('after') or ['0'])[0])
            before = int((query.get('before') or ['0'])[0])
            limit = int((query.get('limit') or ['0'])[0])
            tick(chat, session)
            if after_seq == 0 and limit > 0:
                pool = [x for x in messages if not before or x['seq'] < before]
                out = pool[-limit:]
                more = len(pool) > len(out)
            else:
                cards = [int(x) for x in (query.get('cards') or [''])[0].split(',') if x.isdigit()]
                out = [x for x in messages if x['seq'] > after_seq or x['seq'] in cards]
                more = False
            return 200, {'session': item(session), 'messages': out, 'hasMore': more}
        if action == 'messages' and method == 'POST':
            body = body or {}
            if not isinstance(body, dict) or 'text' not in body:
                body = {'text': '(附件)'}
            replace = int(body.get('replace') or 0)
            if replace:
                session['messages'] = [x for x in messages if x['seq'] < replace]
                session['rewinds'] += 1
                messages = session['messages']
            seq = messages[-1]['seq'] + 1 if messages else 1
            content = {'text': body.get('text', ''), 'checkpoint': f'c{seq}'}
            for field in ('mentions', 'files', 'results', 'mode'):
                if body.get(field):
                    content[field] = body[field]
            if body.get('skill'):
                content['skill'] = {'key': body['skill'], 'name': {'night': '夜景改写', 'trailer': '预告片'}.get(body['skill'], body['skill'])}
            message = {'seq': seq, 'role': 'user', 'kind': 'text', 'createdAt': now(), 'content': content}
            messages.append(message)
            chat['sent'].append(body)
            if body.get('results'):
                _, results = find_card(chat, 'results', body['results'])
                if results:
                    results['content']['status'] = 'changes'
            reply_later(chat, session)
            return 201, message
        if action == 'stop':
            chat['polls'].pop(session['key'], None)
            session['status'] = 'idle'
            session['step'] = ''
            seq = messages[-1]['seq'] + 1 if messages else 1
            messages.append(card(seq, 'event', {'text': 'The user stopped the agent'}, role='event'))
            return 200, item(session)
        if action == 'rewind':
            seq = body['seq']
            target = [x for x in messages if x['seq'] == seq]
            session['messages'] = [x for x in messages if x['seq'] < seq]
            session['rewinds'] += 1
            session['status'] = 'idle'
            return 200, {'session': item(session), 'message': target[0] if target else text(seq, 'user', '')}

    m = re.fullmatch(r'/api/agent/questions/([^/]+)/answer', path)
    if m and method == 'POST':
        session, message = find_card(chat, 'question', m.group(1))
        if message:
            message['content']['status'] = 'answered'
            message['content']['answers'] = body.get('answers', {})
            refresh_status(session)
            reply_later(chat, session)
            return 200, message['content']

    m = re.fullmatch(r'/api/agent/confirmations/([^/]+)', path)
    if m and method == 'POST':
        session, message = find_card(chat, 'confirmation', m.group(1))
        if message:
            message['content']['status'] = 'confirmed' if body.get('confirm') else 'declined'
            message['content']['reason'] = body.get('reason', '')
            refresh_status(session)
            return 200, message['content']

    m = re.fullmatch(r'/api/agent/results/([^/]+)/confirm', path)
    if m and method == 'POST':
        session, message = find_card(chat, 'results', m.group(1))
        if message:
            message['content']['status'] = 'confirmed'
            for entry in message['content']['items']:
                entry['adopted'] = entry['media'] in body.get('adopted', [])
            refresh_status(session)
            return 200, message['content']

    m = re.fullmatch(r'/api/agent/plans/([^/]+)/(run|decline)', path)
    if m and method == 'POST':
        session, message = find_card(chat, 'plan', m.group(1))
        if message:
            content = message['content']
            if m.group(2) == 'run':
                selected = body.get('selected', [])
                total = sum(x['credits'] for x in content['items'] if x['key'] in selected)
                if total != body.get('expected') or content.get('stale'):
                    content['stale'] = False
                    for entry in content['items']:
                        entry['credits'] += 0
                    return 409, {'error': 'The plan changed', 'plan': content}
                content['status'] = 'running'
                for entry in content['items']:
                    entry['selected'] = entry['key'] in selected
                    entry['status'] = 'running' if entry['selected'] else 'skipped'
                content['total'] = total
                session['status'] = 'running'
                session['step'] = 'planning'
            else:
                content['status'] = 'declined'
                content['reason'] = body.get('reason', '')
                refresh_status(session)
            return 200, {'plan': content}

    m = re.fullmatch(r'/api/agent/plans/([^/]+)/items/([^/]+)/(model|sound|retry|skip)', path)
    if m and method == 'POST':
        session, message = find_card(chat, 'plan', m.group(1))
        entry = next((x for x in message['content']['items'] if x['key'] == m.group(2)), None) if message else None
        if entry:
            kind = m.group(3)
            if kind == 'model':
                entry['model'] = body['model']
                entry['auto'] = body['model'] == 'auto'
                entry['modelName'] = 'Auto' if entry['auto'] else body['model']
            elif kind == 'sound':
                entry['muted'] = not body['sound']
                entry['sound'] = body['sound']
            elif kind == 'retry':
                if body.get('check'):
                    return 200, {'credits': entry['credits'], 'usable': 120, 'limited': ''}
                entry['status'] = 'running'
                entry['error'] = None
                return 200, {'plan': message['content'], 'total': entry['credits']}
            else:
                entry['status'] = 'skipped'
            return 200, {'plan': message['content']}

    return None
