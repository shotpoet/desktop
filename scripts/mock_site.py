"""桌面客户端的本机模拟站点：不请求线上站点，供界面联调与旧界面的参照渲染共用。
用法：python3 scripts/mock_site.py（端口取 MOCK_PORT，默认 29021）；扩展数据放进 scripts/mock_plugins/*.py。
"""
import json, re, sys, time, base64, hashlib, os, glob, importlib.util

PORT = int(os.environ.get('MOCK_PORT', '29021'))
HERE = os.path.dirname(os.path.abspath(__file__))
PLUGINS = []
STATE = {}


def load_plugins():
    """scripts/mock_plugins/*.py 里的插件：handle(method, path, query, body, state) 返回 (状态码, JSON) 或 None（交给基础处理）"""
    for path in sorted(glob.glob(os.path.join(HERE, 'mock_plugins', '*.py'))):
        spec = importlib.util.spec_from_file_location(os.path.basename(path)[:-3], path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        PLUGINS.append(module)


def plugin_reply(method, path, query, body, headers):
    for module in PLUGINS:
        if hasattr(module, 'handle_http'):
            result = module.handle_http(method, path, query, body, STATE, headers)
        else:
            result = module.handle(method, path, query, body, STATE)
        if result is not None:
            return result
    return None


def plugin_after(method, path, query, body, result):
    """插件可导出 after(method, path, query, body, state, result)，在基础处理的结果上补数据"""
    for module in PLUGINS:
        if hasattr(module, 'after'):
            result = module.after(method, path, query, body, STATE, result)
    return result

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

TOKEN = 'mock-session-token'
# 站点上不需要登录即可读取的接口
PUBLIC_GET = {'/api/enhancement', '/api/features', '/api/models', '/api/support-links', '/api/generation-availability'}
messages = [
  {'seq':1,'role':'user','kind':'text','createdAt':'','content':{'text':'帮我把第 3 集的分镜改成**夜景**，参考图用 `ref-02.png`。'}},
  {'seq':2,'role':'agent','kind':'thought','createdAt':'','content':{'text':'先读取第 3 集的分镜与资产。'}},
  {'seq':3,'role':'agent','kind':'operation','createdAt':'','content':{'text':'读取了剧本与第 3 集分镜'}},
  {'seq':4,'role':'agent','kind':'todo','createdAt':'','content':{'items':[{'title':'改写镜头 1','status':'completed'},{'title':'改写镜头 2','status':'in_progress'},{'title':'生成分镜图','status':'pending'}]}},
  {'seq':5,'role':'agent','kind':'text','createdAt':'','content':{'text':'已更新分镜：\n\n1. 镜头 1：城市夜景，推进\n2. 镜头 2：人物背影\n3. 镜头 3：霓虹倒影\n\n日本語：夜景に変更しました。한국어: 야경으로 변경했습니다.'}},
  {'seq':6,'role':'agent','kind':'question','createdAt':'','content':{'key':'q1','status':'open','questions':[{'key':'a','question':'夜景的色调偏冷还是偏暖？','options':[{'label':'偏冷'},{'label':'偏暖'}]}]}},
  {'seq':7,'role':'agent','kind':'plan','createdAt':'','content':{'key':'pl1','status':'pending','total':36,'note':'先生成 3 张分镜图','balance':120,'usable':120,'stage':'storyboard','items':[{'key':'it1','name':'分镜图 1','kind':'image','target':{'shot':'s1'},'model':'gpt-image','modelName':'GPT Image','ratio':'16:9','resolution':'1080p','refs':[],'credits':12,'reason':'','selected':True,'dependsOn':[],'status':'pending','attempts':0},{'key':'it2','name':'分镜图 2','kind':'image','target':{'shot':'s1'},'model':'gpt-image','modelName':'GPT Image','ratio':'16:9','resolution':'1080p','refs':[],'credits':12,'reason':'','selected':True,'dependsOn':[],'status':'pending','attempts':0},{'key':'it3','name':'分镜图 3','kind':'image','target':{'shot':'s1'},'model':'gpt-image','modelName':'GPT Image','ratio':'16:9','resolution':'1080p','refs':[],'credits':12,'reason':'','selected':True,'dependsOn':[],'status':'pending','attempts':0}]}},
]
sent = []
auth = {'challenge': None}

class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *a): sys.stderr.write('MOCK ' + (fmt % a) + '\n')
    def js(self, code, body):
        if callable(body):
            return body(self)
        if code == 204:
            self.send_response(204); self.end_headers(); return
        req = getattr(self, '_req', None)
        if req and code == 200:
            code, body = plugin_after(req[0], req[1], req[2], None, (code, body))
        d = json.dumps(body).encode()
        self.send_response(code); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(d))); self.end_headers(); self.wfile.write(d)
    def authed(self):
        if f'sp_session={TOKEN}' in (self.headers.get('Cookie') or ''): return True
        self.js(401, {'message': 'unauthorized'}); return False
    def media(self, path):
        import os
        f = os.path.join(HERE, 'mock_files', os.path.basename(path))
        media = STATE.get('media', {})
        if path in media or os.path.exists(f):
            d = media[path] if path in media else open(f, 'rb').read()
            total = len(d); rng = self.headers.get('Range'); code = 200; extra = None
            if rng and rng.startswith('bytes='):
                a, _, b = rng[6:].partition('-'); start = int(a) if a else 0; end = int(b) if b else total - 1; end = min(end, total - 1)
                d = d[start:end + 1]; code = 206; extra = f'bytes {start}-{end}/{total}'
            ctype = 'video/mp4' if f.endswith('.mp4') else 'application/octet-stream'
            self.send_response(code); self.send_header('Content-Type',ctype); self.send_header('Accept-Ranges','bytes'); self.send_header('Content-Length',str(len(d)))
            if extra: self.send_header('Content-Range', extra)
            self.end_headers()
            try: self.wfile.write(d)
            except Exception: pass
            sys.stderr.write('MOCK FILE ' + path + '\n'); return
        sys.stderr.write('MOCK FILE-MISSING ' + path + '\n'); return self.js(404, {})
    def do_GET(self):
        u = urlparse(self.path); q = parse_qs(u.query)
        self._req = ('GET', u.path, q)
        if u.path == '/desktop/authorize':
            auth['challenge'] = q['challenge'][0]
            sys.stderr.write(f"MOCK AUTHORIZE state={q['state'][0]}\n")
            self.send_response(200); self.send_header('Content-Type','text/html'); self.end_headers(); self.wfile.write(b'ok'); return
        if u.path not in PUBLIC_GET and not u.path.startswith('/api/canvas/shared/') and not self.authed(): return
        plugin = plugin_reply('GET', u.path, q, None, self.headers)
        if plugin is not None: return self.js(plugin[0], plugin[1])
        if u.path.startswith('/api/files/'): return self.media(u.path)
        if u.path == '/api/session': return self.js(200, {'id':7,'email':'test@example.com','name':'测试用户','credits':120,'role':'user','newsletter':False,'connections':{},'creator':False,'features':['agent','mcp'],'permissions':{},'grants':[]})
        if u.path == '/api/agent/projects': return self.js(200, [{'key':'p1','name':'夜景短片','ratio':'16:9','resolution':'1080p','assets':4,'updatedAt':''},{'key':'p2','name':'未命名项目'}])
        if u.path == '/api/agent/projects/p1/version': return self.js(200, {'version':5,'credits':120})
        if u.path == '/api/agent/projects/p1': return self.js(200, {'project':{'key':'p1','name':'夜景短片','ratio':'16:9','resolution':'1080p','imageModel':'auto','videoModel':'auto','style':'','assets':3,'covers':[],'updatedAt':'2026-12-18T00:00:00Z','version':5,'scriptVersion':2,'scriptConfirmedVersion':1,'scriptEdited':[],'storyboardStale':False,'segmentLocked':False,'ownChannel':False},
 'script':{'body':'# 夜景短片\n\n一个关于**雨夜**与霓虹的故事。\n\n- 主角：林夏\n- 地点：旧城区','worldview':'近未来的潮湿城市，霓虹常年不灭。'},
 'episodes':[{'key':'e1','number':1,'title':'雨夜','synopsis':'林夏在雨夜追赶末班车。'},{'key':'e2','number':2,'title':'霓虹','synopsis':'她在霓虹街区发现线索。'}],
 'shots':[{'key':'s1','episode':'e1','number':1,'name':'城市夜景','seconds':5,'prompt':'雨夜城市全景，缓慢推进，霓虹倒映在积水中。','assets':['a1','a2'],'status':'planned','media':[{'key':'m1','kind':'video','number':1,'generation':'g2','output':0,'adopted':True,'status':'ready'}]},
         {'key':'s2','episode':'e1','number':2,'name':'人物背影','seconds':4,'prompt':'林夏撑伞走过街口，背影。','assets':['a1'],'status':'planned','media':[{'key':'m2','kind':'image','number':1,'generation':'g3','output':0,'status':'ready'}]},
         {'key':'s3','episode':'e2','number':1,'name':'','seconds':6,'prompt':'霓虹招牌特写。','assets':[],'status':'skipped','media':[]}],
 'assets':[{'key':'a1','kind':'character','name':'林夏','description':'二十多岁的年轻女性，短发，深色风衣，神情警觉。','tags':['短发','风衣'],'current':1,'versions':[{'number':1,'generation':'g1','output':0}]},
           {'key':'a2','kind':'scene','name':'旧城区街口','description':'湿漉漉的石板路，两侧是亮着霓虹的老式招牌。','tags':None,'current':1,'versions':[{'number':1,'upload':'u1'}]},
           {'key':'a3','kind':'prop','name':'透明雨伞','description':'老旧的透明塑料伞。','tags':[],'current':0,'versions':[{'number':1,'generation':'g9','output':0}]}],
 'edits':[{'key':'ed1','episode':'e1','name':'','revision':3,'timeline':{'tracks':[
  {'key':'main','kind':'video','main':True,'items':[
    {'key':'i1','shot':'s1','media':'m1','transition':{'kind':'fade','duration':1}},
    {'key':'i2','shot':'s2','media':'m2','duration':3}]},
  {'key':'tx','kind':'text','items':[{'key':'t1','start':1.5,'duration':2.5,'text':'雨夜'}]},
  {'key':'au','kind':'audio','items':[{'key':'a1','upload':'u1','start':0,'in':0,'out':6,'muted':False}]}]}},
 {'key':'ed2','episode':'e2','name':'霓虹合集','revision':1,'timeline':{'tracks':[{'key':'main','kind':'video','main':True,'items':None}]}}],
 'exports':[{'key':'x1','episode':'e1','edit':'ed1','number':1,'name':'','status':'done','resolution':'1080p','fps':30},{'key':'x2','episode':'e1','edit':'ed1','number':2,'name':'试导出','status':'failed','error':'x','resolution':'720p','fps':24}],
 'generations':[{'id':1,'key':'g1','kind':'image','model':'gpt-image','prompt':[],'refs':[],'ratio':'16:9','resolution':'1080p','sound':False,'title':'','credits':0,'createdAt':'2026-12-18T00:00:00Z','outputs':[{'id':'o1','kind':'image','status':'succeeded','image':'/api/files/img-a.png','file':'/api/files/img-a.png','width':640,'height':360,'favorite':False,'refundedCredits':0,'credits':0,'storageBytes':1}],'agent':None},{'id':2,'key':'g2','kind':'video','model':'kling','prompt':[],'refs':[],'ratio':'16:9','resolution':'1080p','sound':False,'duration':5,'title':'','credits':0,'createdAt':'2026-12-18T00:00:00Z','outputs':[{'id':'o2','kind':'video','status':'succeeded','image':'/api/files/img-b.jpg','video':'/api/files/v.mp4','file':'/api/files/v.mp4','width':640,'height':360,'favorite':False,'refundedCredits':0,'credits':0,'storageBytes':1}],'agent':None},{'id':3,'key':'g3','kind':'image','model':'gpt-image','prompt':[],'refs':[],'ratio':'9:16','resolution':'1080p','sound':False,'title':'','credits':0,'createdAt':'2026-12-18T00:00:00Z','outputs':[{'id':'o3','kind':'image','status':'succeeded','image':'/api/files/img-c.png','file':'/api/files/img-c.png','width':360,'height':640,'favorite':False,'refundedCredits':0,'credits':0,'storageBytes':1}],'agent':None},{'id':9,'key':'g9','kind':'image','model':'gpt-image','prompt':[],'refs':[],'ratio':'1:1','resolution':'1080p','sound':False,'title':'','credits':0,'createdAt':'2026-12-18T00:00:00Z','outputs':[{'id':'o9','kind':'image','status':'succeeded','image':'/api/files/missing.png','width':100,'height':100,'favorite':False,'refundedCredits':0,'credits':0,'storageBytes':1}],'agent':None}],'uploads':[{'title':'ref','kind':'image','createdAt':'2026-12-18T00:00:00Z','output':{'id':'u1','kind':'image','status':'succeeded','image':'/api/files/img-b.jpg','file':'/api/files/img-b.jpg','width':640,'height':360,'favorite':False,'refundedCredits':0,'credits':0,'storageBytes':1}}],'sessions':[{'key':'s1','title':'分镜讨论','status':'idle','updatedAt':''}],'credits':120})
        if u.path == '/api/agent/projects/p2': return self.js(200, {'sessions':[]})
        if u.path == '/api/agent/sessions/s1/messages':
            after = int(q.get('after',['0'])[0])
            sys.stderr.write(f'MOCK POLL after={after} cards={q.get("cards")}\n')
            out = [m for m in messages if m['seq'] > after]
            return self.js(200, {'session':{'key':'s1','title':'分镜讨论','status':'idle'},'messages':out,'hasMore':False})
        if u.path in ('/api/models','/api/generations','/api/agent/channels','/api/agent/own-models','/api/support-links'): return self.js(200, [])
        if u.path.startswith('/api/locales/'): return self.js(200, {'entries':{}})
        if u.path in ('/api/features','/api/enhancement','/api/store','/api/analytics'): return self.js(200, {})
        self.js(404, {})
    def do_POST(self):
        n = int(self.headers.get('Content-Length',0)); raw = self.rfile.read(n)
        try: body = json.loads(raw or b'{}')
        except Exception:
            # 非 JSON（multipart 等）：原始内容放在 `_raw`，并尽量取出表单里的 `text` 字段
            found = re.findall(rb'name="text"\r\n\r\n(.*?)\r\n--', raw, re.S)
            body = {'_raw': raw, 'multipart': True, 'text': found[0].decode() if found else '(附件)'}
        if self.path == '/api/desktop/session':
            d = base64.urlsafe_b64encode(hashlib.sha256(body['verifier'].encode()).digest()).rstrip(b'=').decode()
            if body['code'] == 'good-code' and d == auth['challenge']:
                data = json.dumps({'id':7,'email':'test@example.com','name':'测试用户','credits':120}).encode()
                self.send_response(200); self.send_header('Content-Type','application/json'); self.send_header('Set-Cookie', f'sp_session={TOKEN}; Path=/; HttpOnly'); self.send_header('Content-Length',str(len(data))); self.end_headers(); self.wfile.write(data); return
            return self.js(401, {'message':'expired'})
        if not self.authed(): return
        plugin = plugin_reply('POST', self.path, {}, body, self.headers)
        if plugin is not None: return self.js(plugin[0], plugin[1])
        if self.path == '/api/agent/sessions/s1/messages':
            m = {'seq': len(messages)+1,'role':'user','kind':'text','createdAt':'','content':{'text':body['text']}}
            messages.append(m); sent.append(body['text']); sys.stderr.write('MOCK SEND ' + body['text'] + '\n')
            messages.append({'seq': len(messages)+1,'role':'agent','kind':'text','createdAt':'','content':{'text':'收到：**' + body['text'] + '**'}})
            return self.js(201, m)
        if self.path == '/api/agent/local-tasks/claim':
            sys.stderr.write('MOCK CLAIM ' + json.dumps(body) + '\n'); return self.js(200, {'tasks': []})
        if self.path == '/api/agent/projects': return self.js(201, {'key':'p3','name':'新项目'})
        if self.path.endswith('/stop'): return self.js(200, {'key':'s1','status':'idle'})
        self.js(404, {})
    def _other(self, method):
        n = int(self.headers.get('Content-Length', 0)); raw = self.rfile.read(n) if n else b''
        try: body = json.loads(raw or b'{}')
        except Exception: body = {}
        u = urlparse(self.path)
        if method == 'DELETE' and u.path == '/api/session':
            sys.stderr.write('MOCK LOGOUT\n'); return self.js(200, {})
        if not self.authed(): return
        plugin = plugin_reply(method, u.path, parse_qs(u.query), body, self.headers)
        if plugin is not None: return self.js(plugin[0], plugin[1])
        self.js(200, {})
    def do_DELETE(self): self._other('DELETE')
    def do_PATCH(self): self._other('PATCH')
    def do_PUT(self): self._other('PUT')

load_plugins()
ThreadingHTTPServer(('127.0.0.1', PORT), H).serve_forever()
