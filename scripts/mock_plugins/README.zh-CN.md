# 模拟站点插件

[English](README.md) | 简体中文

用 `MOCK_TEAM_ROLE` 设置演示团队里的角色，可选 `owner`、`admin`（默认）或 `member`。使用 `http://127.0.0.1:29021/team/join/join-demo` 加入另一团队。将 `join-demo` 换成 `wrong-account` 或 `expired` 可验证邮箱不匹配和邀请过期。设置了 `MOCK_PORT` 时，链接使用对应端口。模拟邀请只写入内存，不发送邮件。

每个功能在本目录下使用一个 Python 文件，如 `chat.py`、`script.py`，集中存放该功能的模拟接口与数据。

每个插件导出 `handle(method, path, query, body, state)`。模拟站点按文件名顺序调用插件。插件处理请求时，返回由 HTTP 状态码和可序列化为 JSON 的值组成的二元组。返回 `None` 时，请求交给下一个插件。所有插件均返回 `None` 时，由模拟站点的内置逻辑处理。

插件通过进程内共享的 `state` 字典保存已发送的消息等数据。对于需要登录的接口，模拟站点在调用插件前校验 Cookie `sp_session=mock-session-token`。
