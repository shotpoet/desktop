"""个人和团队工作区使用独立的画布与生成记录。"""

import os


def team():
    return {
        'key': 'demo', 'name': '镜头组', 'dir': 'teamdemo', 'credits': 480,
        'role': os.getenv('MOCK_TEAM_ROLE', 'admin'), 'cap': 180, 'used': 36,
    }


def handle(method, path, query, body, state):
    if method == 'GET' and path == '/api/teams':
        return 200, [team()]
    if path != '/api/workspace':
        return None
    if method == 'PUT':
        key = (body or {}).get('team', '')
        if key not in ('', 'demo'):
            return 403, {'message': 'Not a member'}
        current = state.get('workspace', '')
        if current != key:
            boards = state.setdefault('workspace_boards', {})
            if 'canvas' in state:
                boards[current] = state.pop('canvas')
            if key in boards:
                state['canvas'] = boards[key]
            state['workspace'] = key
    if method in ('GET', 'PUT'):
        return 200, team() if state.get('workspace') else None
    return None


def after(method, path, query, body, state, result):
    if method == 'GET' and path == '/api/session' and state.get('workspace'):
        return 200, dict(result[1], workspace=team(), credits=team()['credits'])
    return result
