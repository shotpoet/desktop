# 模拟站点插件

每个 `*.py` 导出 `handle(method, path, query, body, state)`，返回 `(状态码, JSON 可序列化对象)` 处理这个请求，返回 `None` 交给基础处理。
`state` 是进程内共享的字典，用来保存插件的可变数据（如发送的消息）。插件按文件名顺序依次尝试；请求已通过会话校验（Cookie `sp_session=mock-session-token`）。
各区域把自己需要的接口与数据放进自己的插件文件，文件名用区域名，如 `chat.py`、`script.py`。
