"""账户与设置区域的模拟数据：资料、设备、积分明细与流水、账单、邀请、MCP、自带渠道与自定义模型，数据形状取自站点 internal/server 的序列化结构"""
import copy, re

AVATAR = 'img-a.png'


def init(state):
    if 'account' in state:
        return state['account']
    logs = []
    kinds = ['charge', 'refund', 'purchase', 'reversal', 'adjust', 'daily', 'referral', 'signup', 'gift', 'expire']
    for i in range(37):
        kind = kinds[i % len(kinds)]
        amount = {'charge': -12 * (i % 5 + 1), 'refund': 12, 'purchase': 500, 'reversal': -500, 'adjust': 20, 'daily': 5, 'referral': 100, 'signup': 50, 'gift': 200, 'expire': -30}[kind]
        logs.append({'kind': kind, 'amount': amount, 'balance': 120 + i * 3, 'title': '雨夜追车 第 %d 镜' % (i + 1) if kind in ('charge', 'refund') else '', 'transcription': kind == 'charge' and i % 7 == 0, 'model': 'gpt-image' if kind in ('charge', 'refund') else '', 'refunded': 12 if kind == 'charge' and i % 2 == 0 else 0, 'createdAt': '2026-12-%02dT%02d:10:00Z' % (18 - i % 17, 8 + i % 12)})
    state['account'] = {
        'name': '测试用户', 'avatar': AVATAR, 'newsletter': False, 'connections': {'google': 'test@example.com', 'discord': ''},
        'devices': [
            {'key': 'd1', 'mobile': False, 'system': 'macOS', 'browser': 'Chrome', 'ip': '203.0.113.7', 'current': True, 'online': True},
            {'key': 'd2', 'mobile': True, 'system': 'iOS', 'browser': 'Safari', 'ip': '198.51.100.23', 'current': False, 'online': False},
            {'key': 'd3', 'mobile': False, 'system': 'Windows', 'browser': 'Edge', 'ip': '192.0.2.15', 'current': False, 'online': True},
        ],
        'logs': logs,
        'lots': {'balance': 120, 'available': 100, 'frozen': 20, 'general': 70, 'restricted': 50, 'other': 8, 'nonExpiring': 0, 'purchased': 70, 'bonus': 0, 'subscription': 0,
                 'lots': [
                     {'source': 'purchase', 'bonus': False, 'restricted': False, 'category': '', 'credits': 40, 'granted': 500, 'createdAt': '2026-11-02T08:00:00Z', 'expiresAt': None, 'frozen': False},
                     {'source': 'purchase', 'bonus': True, 'restricted': False, 'category': '', 'credits': 30, 'granted': 50, 'createdAt': '2026-11-02T08:00:00Z', 'expiresAt': '2027-11-02T08:00:00Z', 'frozen': True},
                     {'source': 'daily', 'bonus': False, 'restricted': True, 'category': 'c1', 'credits': 20, 'granted': 20, 'createdAt': '2026-12-10T08:00:00Z', 'expiresAt': '2026-12-31T08:00:00Z', 'frozen': False},
                     {'source': 'referral', 'bonus': False, 'restricted': True, 'category': 'c2', 'credits': 30, 'granted': 100, 'createdAt': '2026-12-01T08:00:00Z', 'expiresAt': '2027-02-01T08:00:00Z', 'frozen': False},
                     {'source': 'gift', 'bonus': False, 'restricted': False, 'category': '', 'credits': 10, 'granted': 200, 'createdAt': '2026-10-01T08:00:00Z', 'expiresAt': None, 'frozen': False},
                     {'source': 'signup', 'bonus': False, 'restricted': True, 'category': 'c3', 'credits': 5, 'granted': 50, 'createdAt': '2026-09-01T08:00:00Z', 'expiresAt': '2026-12-30T08:00:00Z', 'frozen': False},
                     {'source': 'adjust', 'bonus': False, 'restricted': False, 'category': '', 'credits': 5, 'granted': 5, 'createdAt': '2026-09-02T08:00:00Z', 'expiresAt': None, 'frozen': False},
                 ],
                 'categories': {'c1': {'title': 'Daily free', 'translations': {'zh-CN': '每日免费'}}, 'c2': {'title': '', 'translations': {}}, 'c3': {'title': '', 'translations': {}}}},
        'orders': [{'paymentId': 'pay_%d' % i if i % 4 else '', 'kind': 'custom' if i % 3 == 0 else 'pack', 'gift': i % 5 == 4, 'credits': 500, 'price': 999 + i * 100, 'discount': 0, 'status': 'refunded' if i % 6 == 5 else 'paid', 'createdAt': '2026-11-%02dT10:00:00Z' % (20 - i), 'paidAt': '2026-11-%02dT10:01:00Z' % (20 - i)} for i in range(13)],
        'referral': {'code': 'luna2026', 'invitees': [{'status': s, 'dueAt': '2027-01-05T00:00:00Z' if s == 'pending' else None, 'email': 'f%d***@mail.com' % i, 'joinedAt': '2026-12-%02dT09:00:00Z' % (i + 1), 'reward': 100 if s == 'rewarded' else 0, 'rewardedAt': None} for i, s in enumerate(['rewarded', 'pending', 'revoked', '', 'budget_exhausted', 'ineligible', 'rewarded', '', 'pending', 'rewarded'])]},
        'tokens': [{'key': 't1', 'name': 'Claude Desktop', 'canvas': False, 'createdAt': '2026-12-01T10:00:00Z', 'lastUsedAt': '2026-12-17T12:00:00Z', 'callLimit': 200, 'dailyLimit': None, 'used': 56}, {'key': 't2', 'name': 'Cursor', 'canvas': True, 'createdAt': '2026-12-05T10:00:00Z', 'lastUsedAt': None, 'callLimit': None, 'dailyLimit': None, 'used': 0}],
        'apps': [{'key': 'a1', 'name': 'ChatGPT', 'host': 'chatgpt.com', 'canvas': True, 'createdAt': '2026-12-02T10:00:00Z', 'lastUsedAt': '2026-12-18T01:00:00Z', 'callLimit': None, 'dailyLimit': 1000, 'used': 120}],
        'channels': [{'key': 'ch1', 'name': 'My Atlas', 'provider': 'atlascloud', 'baseUrl': '', 'model': 'gpt-image', 'upstreamModel': '', 'enabled': True, 'createdAt': '2026-12-01T10:00:00Z'}],
        'own_models': [{'key': 'om1', 'id': 'own:om1', 'name': 'My Seedance', 'provider': 'ark', 'baseUrl': '', 'upstreamModel': 'doubao-seedance-1-0-pro-250528', 'spec': {'modes': ['text', 'image'], 'ratios': ['16:9'], 'resolutions': ['720p'], 'durations': [5, 10]}, 'enabled': False, 'createdAt': '2026-12-02T10:00:00Z'}],
    }
    return state['account']


MODELS = [
    {'id': 'gpt-image', 'kind': 'image', 'name': 'GPT Image', 'freeCategories': ['c1', 'c2'], 'freeTiers': {'c2': ['2K:high', '1K']}, 'pricing': {'1K': 12}},
    {'id': 'kling', 'kind': 'video', 'name': 'Kling 2.1', 'freeCategories': ['c2', 'c3'], 'pricing': {'720p': 6}},
    {'id': 'seedance', 'kind': 'video', 'name': 'Seedance Pro', 'freeCategories': ['c3'], 'pricing': {'720p': 5}},
]

PROVIDERS = [
    {'id': 'atlascloud', 'name': 'Atlas Cloud', 'baseUrl': 'https://api.atlascloud.ai', 'documentation': 'https://docs.atlascloud.ai', 'credential': 'api_key', 'balance': True, 'upstreamModel': False, 'models': [{'id': 'gpt-image', 'routed': True}, {'id': 'kling', 'routed': True}]},
    {'id': 'ark', 'name': 'Volcengine Ark', 'baseUrl': 'https://ark.cn-beijing.volces.com/api/v3', 'documentation': '', 'credential': 'api_key', 'balance': False, 'upstreamModel': True, 'models': [{'id': 'seedance', 'routed': False}]},
]


def page_of(items, query, size):
    page = int((query.get('page') or ['1'])[0])
    return items[(page - 1) * size:page * size]


def profile(a, state):
    return {'id': 7, 'email': 'test@example.com', 'name': a['name'], 'avatar': a['avatar'], 'role': 'user', 'credits': a.get('credits', 120), 'newsletter': a['newsletter'], 'connections': a['connections'], 'creator': False, 'features': ['agent', 'mcp'], 'restrictedCredits': 50, 'freeCreditsByCategory': {'c1': 20, 'c2': 30}, 'dailyBonus': 0}


def handle(method, path, query, body, state):
    a = init(state)
    path = path.split('?')[0]
    body = body if isinstance(body, dict) else {}

    if path == '/api/session' and method == 'GET':
        return 200, profile(a, state)
    if path == '/api/account' and method == 'PATCH':
        if 'name' in body: a['name'] = body['name']
        return 200, profile(a, state)
    if path == '/api/account/newsletter' and method == 'PUT':
        a['newsletter'] = bool(body.get('subscribed'))
        return 200, profile(a, state)
    if path == '/api/account/avatar' and method == 'PUT':
        return 200, profile(a, state)
    m = re.fullmatch(r'/api/account/connections/(\w+)', path)
    if m and method == 'DELETE':
        a['connections'].pop(m.group(1), None)
        return 200, profile(a, state)
    if path == '/api/devices':
        if method == 'GET': return 200, a['devices']
        if method == 'DELETE': a['devices'] = []; return 200, {}
    m = re.fullmatch(r'/api/devices/(\w+)', path)
    if m and method == 'DELETE':
        a['devices'] = [d for d in a['devices'] if d['key'] != m.group(1)]
        return 200, {}
    if path == '/api/models' and method == 'GET': return 200, MODELS
    if path == '/api/support-links' and method == 'GET': return 200, {'feedback': 'mailto:support@shotpoet.ai', 'x': '', 'discord': '', 'youtube': ''}
    if path == '/api/agent/projects/p1/credits' and method == 'GET':
        return 200, {'balance': 120, 'spent': 84, 'assetImages': {'count': 4, 'credits': 48}, 'storyboards': {'count': 0, 'credits': 0}, 'videos': {'count': 3, 'credits': 30}, 'regenerations': {'count': 1, 'credits': 6}, 'local': {'count': 2, 'cost': 1.37, 'partial': False}}

    if path == '/api/credit-lots' and method == 'GET': return 200, a['lots']
    if path == '/api/credit-logs' and method == 'GET':
        kind = (query.get('kind') or [''])[0]
        items = [l for l in a['logs'] if not kind or l['kind'] == kind]
        return 200, {'items': page_of(items, query, 10), 'total': len(items), 'pageSize': 10}
    if path == '/api/credit-logs/export' and method == 'GET':
        kind = (query.get('kind') or [''])[0]
        return 200, {'items': [l for l in a['logs'] if not kind or l['kind'] == kind]}
    if path == '/api/gift-cards/redeem' and method == 'POST':
        if body.get('code', '').strip() == 'SP-OK': return 200, {'credits': 100, 'balance': 220, 'restricted': False}
        return 400, {'message': 'The code is invalid or has already been used'}
    if path == '/api/credit-orders' and method == 'GET':
        return 200, {'items': page_of(a['orders'], query, 10), 'total': len(a['orders']), 'pageSize': 10}
    if path.startswith('/api/invoices/') and method == 'GET': return 200, {'ok': True}

    if path == '/api/referral' and method == 'GET':
        r = a['referral']; page = int((query.get('page') or ['1'])[0])
        return 200, {'enabled': True, 'minimumPayment': 900, 'delayDays': 7, 'validDays': 60, 'giftEligible': False, 'monthlyLimit': 5, 'code': r['code'], 'reward': 100, 'items': r['invitees'][(page - 1) * 8:page * 8], 'total': len(r['invitees'])}
    if path == '/api/referral/code' and method == 'PUT':
        if body.get('code') == 'taken': return 400, {'message': 'This invite code is taken'}
        a['referral']['code'] = body.get('code', a['referral']['code'])
        return 200, {'code': a['referral']['code']}

    if path == '/api/mcp/tokens':
        if method == 'GET': return 200, a['tokens']
        if method == 'POST':
            name = body.get('name', '').strip()
            if not name or len(name) > 60 or not isinstance(body.get('canvas', False), bool):
                return 400, {'message': 'Invalid access token'}
            if len(a['tokens']) >= 10:
                return 400, {'message': 'You can have up to 10 access tokens. Revoke one first'}
            number = a['next_token'] = a.get('next_token', 10) + 1
            t = {'key': f't{number}', 'name': name, 'canvas': body.get('canvas', False), 'createdAt': '2026-12-19T10:00:00Z', 'lastUsedAt': None, 'callLimit': None, 'dailyLimit': None, 'used': 0}
            a['tokens'].insert(0, t)
            return 201, dict(t, token='spt_mock_0123456789abcdef')
    m = re.fullmatch(r'/api/mcp/(tokens|apps)/(\w+)', path)
    if m and method == 'DELETE':
        grants = a[m.group(1)]
        for grant in grants:
            if grant['key'] == m.group(2):
                grants.remove(grant)
                return 204, None
        return 404, {}
    if path == '/api/mcp/apps' and method == 'GET': return 200, a['apps']
    m = re.fullmatch(r'/api/mcp/grants/(\w+)/limits', path)
    if m and method == 'PUT':
        for t in a['tokens'] + a['apps']:
            if t['key'] == m.group(1): t['callLimit'] = body.get('callLimit'); t['dailyLimit'] = body.get('dailyLimit')
        return 200, {'callLimit': body.get('callLimit'), 'dailyLimit': body.get('dailyLimit')}

    if path == '/api/agent/channels/providers' and method == 'GET': return 200, PROVIDERS
    for name, key in (('channels', 'channels'), ('own-models', 'own_models')):
        base = '/api/agent/' + name
        if path == base:
            if method == 'GET': return 200, a[key]
            if method == 'POST':
                item = dict(body, key='n%d' % (len(a[key]) + 10), enabled=True, createdAt='2026-12-19T10:00:00Z')
                item.setdefault('id', 'own:' + item['key'])
                a[key].append(item)
                return 201, item
        m = re.fullmatch(base + r'/(\w+)', path)
        if m:
            k = m.group(1)
            if method == 'PATCH':
                for item in a[key]:
                    if item['key'] == k: item.update(body)
                return 200, next(i for i in a[key] if i['key'] == k)
            if method == 'DELETE':
                a[key] = [i for i in a[key] if i['key'] != k]
                return 200, {}
    return None
