"""团队成员、邀请与工作区。个人和团队各自保存画布与生成记录。"""

import os
import time
from datetime import datetime, timedelta, timezone


def stamp(days=0):
    return (datetime.now(timezone.utc) + timedelta(days=days)).isoformat()


def member(key, name, role, used, me=False):
    return {'key': key, 'name': name, 'role': role, 'used': used, 'self': me, 'capMode': 'default',
            'email': f'{key}@example.com', 'joinedAt': stamp(-4)}


def new_team(key, name, role):
    members = [member('test', '测试用户', role, 36, True)]
    if role != 'owner':
        members.append(member('yu', '小雨', 'owner', 58))
    members.append(member('ling', '林凌', 'member', 24))
    return dict(key=key, name=name, credits=480, memberCap=180, seatLimit=6, members=members, invites=[])


def teams(state):
    if 'teams' not in state:
        demo = new_team('demo', '镜头组', os.getenv('MOCK_TEAM_ROLE', 'admin'))
        demo['invites'].append(dict(key='sample', email='editor@example.com', role='member', inviter='小雨', expiresAt=stamp(3)))
        state['teams'] = {'demo': demo}
    return state['teams']


def membership(data):
    return next(m for m in data['members'] if m['self'])


def workspace(data):
    if data is None:
        return None
    user = membership(data)
    return dict(key=data['key'], name=data['name'], dir='team' + data['key'], credits=data['credits'],
                role=user['role'], cap=user.get('cap', data['memberCap']), used=user['used'])


def switch(state, key):
    current = state.get('workspace', '')
    if current != key:
        boards = state.setdefault('workspace_boards', {})
        if 'canvas' in state:
            boards[current] = state.pop('canvas')
        if key in boards:
            state['canvas'] = boards[key]
        state['workspace'] = key


def invitation(method, path, state):
    key = path[2]
    if key not in ('join-demo', 'wrong-account', 'expired'):
        return 404, {}
    matches = key != 'wrong-account'
    status = 'expired' if key == 'expired' else ('accepted' if state.get('joined') else 'pending')
    if method == 'GET':
        return 200, dict(team='灯光组', inviter='小雨', email='t***@example.com' if matches else 'l***@example.com', state=status, matches=matches)
    if method == 'POST' and path[3:] == ['accept'] and matches and status == 'pending':
        state['joined'] = True
        teams(state)['lights'] = new_team('lights', '灯光组', 'member')
        return 200, {'team': 'lights'}
    return 403, {}


def handle(method, path, query, body, state):
    parts = path.strip('/').split('/')
    if parts[:2] == ['api', 'team-invites'] and len(parts) >= 3:
        return invitation(method, parts, state)
    if path == '/api/workspace':
        if method == 'PUT':
            key = (body or {}).get('team', '')
            if key and key not in teams(state):
                return 403, {'message': 'Not a member'}
            switch(state, key)
        return 200, workspace(teams(state).get(state.get('workspace')))
    if parts[:2] != ['api', 'teams']:
        return None
    available = teams(state)
    if len(parts) == 2:
        if method == 'GET':
            return 200, [workspace(d) for d in available.values()]
        if method == 'POST':
            if any(membership(d)['role'] == 'owner' for d in available.values()):
                return 409, {'message': 'You already own a team'}
            key = body.get('key') or f'team{time.time_ns()}'
            if key in available:
                return 400, {'message': 'This team ID is already taken'}
            data = new_team(key, body['name'], 'owner')
            data['members'] = [membership(data)]
            available[key] = data
            return 200, workspace(data)
        return 405, {}
    data = available.get(parts[2])
    if data is None:
        return 404, {}
    me = membership(data)
    role = me['role']
    manager = role in ('owner', 'admin')
    members, invites = data['members'], data['invites']
    seats = len(members) + len(invites)
    route = parts[3:]
    if not route and method == 'GET':
        rows = []
        for m in members:
            row = dict(m, cap=m.get('cap', data['memberCap']))
            if not manager and not m['self']:
                row.update(cap=None, used=None)
                row.pop('capMode')
            rows.append(row)
        return 200, dict(data, role=role, seats=seats, members=rows, invites=invites if manager else [])
    if route == ['leave'] and method == 'POST' and role != 'owner':
        if state.get('workspace') == data['key']:
            switch(state, '')
        del available[data['key']]
        return 204, None
    if not manager:
        return 403, {}
    if not route and method == 'PATCH':
        if 'name' in body and role == 'owner':
            data['name'] = body['name']
        elif 'memberCap' in body:
            data['memberCap'] = body['memberCap']
        else:
            return 403, {}
        return 204, None
    if route == ['transfer'] and method == 'POST' and role == 'owner':
        target = next((m for m in members if m['key'] == body['member'] and not m['self']), None)
        if not target:
            return 404, {}
        me['role'], target['role'] = 'admin', 'owner'
        return 204, None
    if len(route) == 2 and route[0] == 'members':
        target = next((m for m in members if m['key'] == route[1]), None)
        if not target or (target['role'] == 'owner' and not target['self']):
            return 403, {}
        if method == 'DELETE' and not target['self']:
            members.remove(target)
        elif method == 'PATCH' and 'role' in body and role == 'owner' and not target['self']:
            target['role'] = body['role']
        elif method == 'PATCH' and 'capMode' in body:
            target['capMode'] = body['capMode']
            if target['capMode'] == 'default':
                target.pop('cap', None)
            else:
                target['cap'] = body.get('cap')
        else:
            return 403, {}
        return 204, None
    if route == ['invites'] and method == 'POST':
        if seats >= data['seatLimit']:
            return 409, {'message': 'This team has no seats left'}
        if body['role'] == 'admin' and role != 'owner':
            return 403, {}
        if any(item['email'] == body['email'] for item in members + invites):
            return 409, {'message': 'This email is already invited'}
        item = dict(key=f'i{time.time_ns()}', email=body['email'], role=body['role'], inviter=me['name'], expiresAt=stamp(7))
        invites.append(item)
        return 200, item
    if len(route) >= 2 and route[0] == 'invites':
        target = next((i for i in invites if i['key'] == route[1]), None)
        if not target:
            return 404, {}
        if method == 'POST' and route[2:] == ['resend']:
            target['expiresAt'] = stamp(7)
        elif method == 'DELETE':
            invites.remove(target)
        else:
            return 405, {}
        return 204, None
    return 404, {}


def after(method, path, query, body, state, result):
    if method == 'GET' and path == '/api/session' and result[0] == 200:
        current = workspace(teams(state).get(state.get('workspace')))
        response = dict(result[1], features=[*result[1]['features'], 'team'])
        if current:
            response.update(workspace=current, credits=current['credits'])
        return 200, response
    return result
