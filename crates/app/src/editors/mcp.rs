//! 本机剪辑器的 MCP 标准输入输出会话，每次只发送一个请求

use std::{process::Stdio, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

use crate::i18n::{t, t_with};

const MAX_REPLY: u64 = 16 * 1024 * 1024;

pub(super) struct Mcp {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

fn invalid() -> String {
    t("editors.protocol")
}

pub(super) fn message(value: &Value) -> Option<String> {
    [&value["userGuidance"]["message"], &value["error"]["message"], &value["message"], &value["error"], &value["content"][0]["text"]]
        .iter()
        .filter_map(|v| v.as_str())
        .find(|text| !text.trim().is_empty())
        .map(|text| text.trim().chars().take(400).collect())
}

impl Mcp {
    pub async fn start(mut command: Command, required: &[&str]) -> Result<Self> {
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context(t("editors.startFailed"))?;
        let mut client = Self {
            input: process.stdin.take().context(invalid())?,
            output: BufReader::new(process.stdout.take().context(invalid())?),
            process,
            id: 0,
        };
        let server = client
            .request(
                "initialize",
                json!({
                    "protocolVersion":"2025-06-18",
                    "capabilities":{},
                    "clientInfo":{"name":"ShotPoet","version":env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        ensure!(server["capabilities"]["tools"].is_object(), "{}", invalid());
        client.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await?;

        let mut missing = required.to_vec();
        let mut params = json!({});
        for _ in 0..32 {
            let list = client.request("tools/list", params).await?;
            let tools = list["tools"].as_array().context(invalid())?;
            missing.retain(|name| !tools.iter().any(|tool| tool["name"] == *name));
            if missing.is_empty() {
                return Ok(client);
            }
            let Some(cursor) = list["nextCursor"].as_str().filter(|s| !s.is_empty()) else { break };
            params = json!({"cursor":cursor});
        }
        bail!(t_with("editors.missingTools", &[("tools", missing.join(", "))]))
    }

    async fn write(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let id = self.id;
        timeout(Duration::from_secs(120), async {
            self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).await?;
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                let n = (&mut self.output).take(MAX_REPLY).read_until(b'\n', &mut bytes).await?;
                ensure!(n != 0, "{}", t("editors.closed"));
                ensure!(n < MAX_REPLY as usize, "{}", invalid());
                let reply: Value = serde_json::from_slice(&bytes).context(invalid())?;
                ensure!(reply["jsonrpc"] == "2.0", "{}", invalid());
                if let Some(method) = reply["method"].as_str() {
                    if let Some(request) = reply.get("id") {
                        let answer = if method == "ping" {
                            json!({"jsonrpc":"2.0","id":request,"result":{}})
                        } else {
                            json!({"jsonrpc":"2.0","id":request,"error":{"code":-32601,"message":"Method not found"}})
                        };
                        self.write(answer).await?;
                    }
                    continue;
                }
                ensure!(reply["id"] == id, "{}", invalid());
                if let Some(error) = reply.get("error") {
                    bail!(message(error).unwrap_or_else(invalid));
                }
                return reply.get("result").cloned().context(invalid());
            }
        })
        .await
        .context(t("editors.timeout"))?
    }

    pub async fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let mut reply = self.request("tools/call", json!({"name":name,"arguments":arguments})).await?;
        let value = if reply["structuredContent"].is_object() {
            reply["structuredContent"].take()
        } else {
            reply["content"][0]["text"].as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default()
        };
        let error = &value["error"];
        if reply["isError"] == true
            || value["success"] == false
            || value["ok"] == false
            || error.is_object()
            || error == true
            || error.as_str().is_some_and(|s| !s.is_empty())
        {
            bail!(message(&value["failure"]).or_else(|| message(&value)).or_else(|| message(&reply)).unwrap_or_else(invalid));
        }
        ensure!(value.is_object(), "{}", invalid());
        Ok(value)
    }

    pub async fn close(mut self) {
        drop(self.input);
        if timeout(Duration::from_secs(3), self.process.wait()).await.is_err() {
            let _ = self.process.kill().await;
        }
    }
}
