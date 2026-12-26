"""画布剪辑台的字幕擦除、精确擦除和生成记录。"""
from datetime import datetime, timezone
import re
import time


def handle(method, path, query, body, state):
    if method == 'GET' and path == '/api/subtitle-erasure':
        return 200, {'available': True, 'creditsPerMinute': 12,
                     'precise': [{'tier': '720p', 'edge': 720, 'creditsPerMinute': 18},
                                 {'tier': '1080p', 'edge': 0, 'creditsPerMinute': 30}]}
    if method == 'GET' and (match := re.fullmatch(r'/api/generations/(erase[0-9]+)', path)):
        record = state.get('erased', {}).get(match[1])
        if not record:
            return 404, {}
        output = record['outputs'][0]
        output.update(status='succeeded', file=record['videos'][0], video=record['videos'][0], image='/api/files/sb-a.jpg')
        return 200, {'generation': record, 'credits': 117}
    if method != 'POST' or path != '/api/subtitle-erasures':
        return None

    boxes = body.get('boxes', [])
    ranges = body.get('ranges', [])
    precise = body.get('precise', False)
    if not body.get('requestId') or not body.get('video') or len(boxes) > 20 or (precise and not boxes):
        return 400, {'message': '请检查视频和擦除区域'}
    if any(not (0 <= box['left'] < box['right'] <= 1 and 0 <= box['top'] < box['bottom'] <= 1) for box in boxes):
        return 400, {'message': '擦除区域超出画面'}
    if len(ranges) > 5 or (ranges and not precise) or any(
        part['end'] - part['start'] < 0.499 or part['start'] < (ranges[i-1]['end'] if i else 0)
        for i, part in enumerate(ranges)
    ):
        return 400, {'message': '擦除时段无效'}

    number = time.time_ns()
    key = f'erase{number}'
    output = {'id': f'{key}_0', 'kind': 'video', 'width': 640, 'height': 360, 'status': 'running',
              'credits': 3, 'refundedCredits': 0, 'favorite': False, 'storageBytes': 1, 'duration': 8}
    record = {'key': key, 'id': number // 1000000, 'title': '擦除字幕', 'kind': 'video', 'erased': True, 'agent': None,
              'model': 'precise-erase' if precise else 'subtitle-erase', 'ratio': '16:9', 'resolution': '1080p',
              'videos': [body['video']], 'refs': [], 'prompt': [], 'outputs': [output], 'duration': 8, 'sound': True,
              'createdAt': datetime.now(timezone.utc).isoformat(timespec='milliseconds'), 'credits': 3}
    state.setdefault('erased', {})[key] = record
    if 'canvas' in state:
        state['canvas']['generated'].append(record)
    return 201, {'generation': record, 'credits': 117}
