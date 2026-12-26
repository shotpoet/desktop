# 模拟站点插件

[English](README.md) | 简体中文

每个功能在本目录下使用一个 Python 文件，如 `chat.py`、`script.py`，集中存放该功能的模拟接口与数据。

每个插件导出 `handle(method, path, query, body, state)`。模拟站点按文件名顺序调用插件。插件处理请求时，返回由 HTTP 状态码和可序列化为 JSON 的值组成的二元组。返回 `None` 时，请求交给下一个插件。所有插件均返回 `None` 时，由模拟站点的内置逻辑处理。

插件通过进程内共享的 `state` 字典保存已发送的消息等数据。对于需要登录的接口，模拟站点在调用插件前校验 Cookie `sp_session=mock-session-token`。
