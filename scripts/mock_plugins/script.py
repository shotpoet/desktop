"""剧本阶段的模拟接口：剧本保存、确认、版本历史与恢复，分集的增删改与排序。
数据形状取自站点 internal/agent/script.go；工作台（GET /api/agent/projects/<key>）经基础处理取回后叠加这里的剧本、版本与分集。
项目 p1 有完整的剧本与历史版本，p4 是剧本为空且 Agent 正在写剧本的项目，p6 是剧本为空的项目，p5 的版本恢复固定返回 409。"""
import json, os, re, time, urllib.request

PORT = int(os.environ.get('MOCK_PORT', '29021'))
TOKEN = 'mock-session-token'

STORY_V1 = '# 夜景短片\n\n一个关于雨夜与霓虹的故事。'
STORY_V2 = '''# 夜景短片

一个关于**雨夜**与霓虹的故事。林夏在末班车离站前赶到了街口，却发现站牌上的时刻表被人换过。

## 人物

- 林夏：二十多岁，短发，深色风衣，神情警觉
- 老周：旧城区的修车师傅，说话慢，记性极好

## 第一幕

> 屏幕是暗的。先听见雨声，然后才是霓虹。

林夏撑着*透明雨伞*走过街口，积水里倒映着招牌。她停下来，看了一眼手机上的 `23:47`。

1. 末班车已经开走
2. 站牌上的时刻表被换过
3. 街对面有人在看她

### 备忘

- [x] 确认片长 3 分钟
- [ ] 补充老周的出场镜头

| 场次 | 地点 | 时长 |
| --- | --- | --- |
| 1 | 旧城区街口 | 40 秒 |
| 2 | 修车铺 | 55 秒 |

---

~~她本想回家。~~ 但站牌上的字让她改了主意。

```
INT. 修车铺 - NIGHT
```
'''
WORLD_V1 = '近未来的潮湿城市，霓虹常年不灭。'
WORLD_V2 = '''# 世界观

近未来的**潮湿城市**，霓虹常年不灭，雨一年下十个月。

## 规则

- 末班车 23:50 准时发出，不等任何人
- 旧城区的招牌不许关灯

## 势力

1. 电车公司：掌握全部站牌与时刻表
2. 修车行会：旧城区的老住户，彼此认识
'''

EPISODES = [
    {'key': 'e1', 'number': 1, 'title': '雨夜', 'synopsis': '林夏在雨夜追赶末班车。'},
    {'key': 'e2', 'number': 2, 'title': '霓虹', 'synopsis': '她在霓虹街区发现线索。'},
]


def now(offset=0):
    return time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(time.time() - offset))


def project_state(state, key):
    projects = state.setdefault('script_projects', {})
    if key not in projects:
        if key in ('p4', 'p6'):
            projects[key] = {'body': '', 'worldview': '', 'versions': [], 'confirmed': 0, 'bump': 0, 'episodes': [], 'seq': 0}
        else:
            projects[key] = {
                'body': STORY_V2, 'worldview': WORLD_V2, 'confirmed': 1, 'bump': 0, 'seq': 0,
                'versions': [
                    {'number': 1, 'author': 'agent', 'edited': [], 'createdAt': now(86400 * 2), 'body': STORY_V1, 'worldview': WORLD_V1},
                    {'number': 2, 'author': 'agent', 'edited': [], 'createdAt': now(3600), 'body': STORY_V2, 'worldview': WORLD_V2},
                ],
                'episodes': [dict(item) for item in EPISODES],
            }
    return projects[key]


def base_workspace(key):
    request = urllib.request.Request(f'http://127.0.0.1:{PORT}/api/agent/projects/{key}?__base=1', headers={'Cookie': f'sp_session={TOKEN}'})
    with urllib.request.urlopen(request) as response:
        return json.loads(response.read())


def snapshot(project, number):
    item = next((entry for entry in project['versions'] if entry['number'] == number), None)
    if item is None:
        return None
    return {
        'number': item['number'], 'author': item['author'], 'edited': item['edited'], 'createdAt': item['createdAt'],
        'document': {'body': item['body'], 'worldview': item['worldview'], 'spec': {'ratio': '16:9', 'resolution': '1080p'}},
        'episodes': [{'key': e['key'], 'number': e['number'], 'title': e['title'], 'synopsis': e['synopsis'], 'screenplay': ''} for e in project['episodes']],
        'shots': {'1': [{'key': 's1', 'number': 1, 'name': '城市夜景', 'shotSize': '', 'camera': '', 'seconds': 5, 'action': '', 'dialogue': '', 'assets': ['a1'], 'prompt': '雨夜城市全景，缓慢推进，霓虹倒映在积水中。', 'scene': ''}]} if number > 1 else {},
    }


def write(project, body, worldview, author='user', edited=None):
    project['body'], project['worldview'] = body, worldview
    number = len(project['versions']) + 1
    project['versions'].append({'number': number, 'author': author, 'edited': edited or [], 'createdAt': now(), 'body': body, 'worldview': worldview})
    project['bump'] += 1
    return number


def handle(method, path, query, body, state):
    if '__base' in query:
        return None

    match = re.fullmatch(r'/api/agent/projects/(p\d+)(/.*)?', path)

    if match:
        key, rest = match.group(1), match.group(2) or ''
        project = project_state(state, key)

        if method == 'GET' and rest == '':
            workspace = base_workspace('p1' if key in ('p1', 'p5') else key) if key in ('p1', 'p5') else {'project': {'key': key, 'name': {'p4': '新剧本', 'p6': '空剧本'}.get(key, key), 'ratio': '16:9', 'resolution': '1080p', 'version': 1}, 'sessions': [], 'episodes': [], 'shots': [], 'assets': []}
            workspace['project'].update(key=key, scriptVersion=len(project['versions']), scriptConfirmedVersion=project['confirmed'], version=5 + project['bump'],
                                        storyboardStale=len(project['versions']) > 2, scriptEdited=[])
            workspace['script'] = {'body': project['body'], 'worldview': project['worldview'], 'spec': {'ratio': '16:9', 'resolution': '1080p'}} if project['versions'] else None
            workspace['episodes'] = project['episodes']

            if key == 'p4':
                workspace['sessions'] = [{'key': 's4', 'title': '写剧本', 'status': 'running', 'step': 'writing_script', 'updatedAt': ''}]

            return 200, workspace

        if method == 'GET' and rest == '/version':
            return 200, {'version': 5 + project['bump'], 'credits': 120}

        if rest == '/script' and method == 'PUT':
            changed = ('body' in body and body['body'] != project['body']) or ('worldview' in body and body['worldview'] != project['worldview'])
            project['seq'] += 1
            project.setdefault('puts', []).append(body)

            if not changed:
                return 200, {'version': len(project['versions']), 'merged': False}

            edited = ['body:' + ('worldview' if 'worldview' in body and 'body' not in body else 'story')]
            number = write(project, body.get('body', project['body']), body.get('worldview', project['worldview']), 'user', edited)

            return 200, {'version': number, 'merged': False}

        if rest == '/script/confirm' and method == 'POST':
            project['confirmed'] = len(project['versions'])
            project['bump'] += 1
            return 200, {'version': project['confirmed']}

        if rest == '/script/versions' and method == 'GET':
            return 200, [{k: v[k] for k in ('number', 'author', 'edited', 'createdAt')} for v in reversed(project['versions'])] or None

        found = re.fullmatch(r'/script/versions/(\d+)(/restore)?', rest)

        if found:
            number = int(found.group(1))
            item = snapshot(project, number)

            if item is None:
                return 404, {'message': 'version not found'}

            if method == 'GET' and not found.group(2):
                return 200, item

            if method == 'POST' and found.group(2):
                if key == 'p5':
                    return 409, {'message': 'The restore would overwrite shots that already have adopted media'}

                source = project['versions'][number - 1]

                return 200, {'version': write(project, source['body'], source['worldview'], 'user')}

        if rest == '/episodes' and method == 'POST':
            number = len(project['episodes']) + 1
            episode = {'key': f'e{int(time.time() * 1000) % 100000}', 'number': number, 'title': body.get('title') or f'第 {number} 集', 'synopsis': ''}
            project['episodes'].append(episode)
            project['bump'] += 1
            return 201, episode

        if rest == '/episodes/insert' and method == 'POST':
            index = max(0, min(int(body.get('index', 0)), len(project['episodes'])))
            episode = {'key': f'e{int(time.time() * 1000) % 100000}', 'number': index + 1, 'title': body.get('title') or f'第 {index + 1} 集', 'synopsis': ''}
            project['episodes'].insert(index, episode)
            for number, item in enumerate(project['episodes'], 1):
                item['number'] = number
            project['bump'] += 1
            return 201, episode

        if rest == '/episodes/order' and method == 'PUT':
            order = {name: index for index, name in enumerate(body.get('keys', []))}
            project['episodes'].sort(key=lambda item: order.get(item['key'], 99))
            for number, item in enumerate(project['episodes'], 1):
                item['number'] = number
            project['bump'] += 1
            return 200, {}

    match = re.fullmatch(r'/api/agent/episodes/(\w+)', path)

    if match and method in ('PATCH', 'DELETE'):
        for project in state.get('script_projects', {}).values():
            item = next((e for e in project['episodes'] if e['key'] == match.group(1)), None)
            if item is None:
                continue
            if method == 'PATCH':
                item.update({k: v for k, v in body.items() if k in ('title', 'synopsis')})
            else:
                project['episodes'].remove(item)
                for number, entry in enumerate(project['episodes'], 1):
                    entry['number'] = number
            project['bump'] += 1
            return 200, {}

    if method == 'GET' and path == '/api/agent/projects':
        return 200, [{'key': 'p1', 'name': '夜景短片', 'ratio': '16:9', 'resolution': '1080p', 'assets': 4, 'updatedAt': ''}, {'key': 'p4', 'name': '新剧本', 'updatedAt': ''}, {'key': 'p5', 'name': '冲突项目', 'updatedAt': ''}, {'key': 'p6', 'name': '空剧本', 'updatedAt': ''}]

    if method == 'GET' and path == '/api/agent/sessions/s4/messages':
        return 200, {'session': {'key': 's4', 'title': '写剧本', 'status': 'running', 'step': 'writing_script'}, 'messages': [], 'hasMore': False}

    return None
