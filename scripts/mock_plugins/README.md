# Mock server plugins

English | [简体中文](README.zh-CN.md)

Set `MOCK_TEAM_ROLE` to `owner`, `admin` (default) or `member` to choose the account's role in the demo team. Use `http://127.0.0.1:29021/team/join/join-demo` to join another team. Replace `join-demo` with `wrong-account` or `expired` to check invalid invitations. Use the server's port if you set `MOCK_PORT`. Mock invitations stay in memory and send no email.

Add one Python file per feature in this directory, such as `chat.py` or `script.py`. Keep the feature's mock endpoints and data in that file.

Each plugin exports `handle(method, path, query, body, state)`. The server calls plugins in filename order. Return a tuple of the HTTP status code and a JSON-serializable value to handle the request. Return `None` to pass it to the next plugin. If all plugins return `None`, the server uses its built-in handler.

Plugins share the in-memory `state` dictionary for data such as sent messages. For authenticated endpoints, the server validates the `sp_session=mock-session-token` cookie before calling plugins.
