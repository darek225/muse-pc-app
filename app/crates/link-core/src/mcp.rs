//! Basic MCP host (Phase 3): proxies JSON-RPC 2.0 over stdio to
//! local MCP server processes configured in data_dir/mcp_servers.json
//! ([{"name","command","args"}]). Servers spawn lazily on first use
//! and are reused; a dead server respawns once on the next call.
//! The standard initialize handshake runs on spawn.

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Deserialize)]
pub struct McpServerCfg {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

pub fn load_config(data_dir: &Path) -> Vec<McpServerCfg> {
    std::fs::read_to_string(data_dir.join("mcp_servers.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

struct ServerProc {
    _child: Child,
    stdin: ChildStdin,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: u64,
}

pub struct McpHost {
    data_dir: PathBuf,
    procs: Mutex<HashMap<String, ServerProc>>,
}

impl McpHost {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            procs: Mutex::new(HashMap::new()),
        }
    }

    pub fn servers(&self) -> Vec<McpServerCfg> {
        load_config(&self.data_dir)
    }

    async fn spawn(srv: &McpServerCfg) -> Result<ServerProc> {
        let mut builder = Command::new(&srv.command);
        builder
            .args(&srv.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        crate::spawn::no_window(&mut builder);
        let mut child = builder
            .spawn()
            .with_context(|| format!("spawn mcp server {}", srv.name))?;
        let stdin = child.stdin.take().context("mcp stdin")?;
        let stdout = child.stdout.take().context("mcp stdout")?;
        let mut proc = ServerProc {
            _child: child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            next_id: 1,
        };
        // Standard handshake: initialize, then notifications/initialized.
        let _ = Self::request_in(&mut proc, "initialize", json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "muse-pc", "version": "0.1"}
        }))
        .await?;
        Self::notify_in(&mut proc, "notifications/initialized", json!({})).await?;
        Ok(proc)
    }

    async fn write_msg(proc: &mut ServerProc, v: &Value) -> Result<()> {
        let mut line = serde_json::to_string(v)?;
        line.push('\n');
        proc.stdin.write_all(line.as_bytes()).await?;
        proc.stdin.flush().await?;
        Ok(())
    }

    async fn request_in(proc: &mut ServerProc, method: &str, params: Value) -> Result<Value> {
        let id = proc.next_id;
        proc.next_id += 1;
        Self::write_msg(proc, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        loop {
            let line = proc
                .lines
                .next_line()
                .await?
                .context("mcp server closed stdout")?;
            let v: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue, // skip non-JSON noise lines
            };
            if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                if let Some(err) = v.get("error") {
                    anyhow::bail!("mcp error: {err}");
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
            // Notifications / other ids: keep reading.
        }
    }

    async fn notify_in(proc: &mut ServerProc, method: &str, params: Value) -> Result<()> {
        Self::write_msg(proc, &json!({"jsonrpc": "2.0", "method": method, "params": params})).await
    }

    /// Run a request against a server, respawning it once if the
    /// cached process died.
    async fn request(&self, server: &str, method: &str, params: Value) -> Result<Value> {
        for attempt in 0..2 {
            let mut procs = self.procs.lock().await;
            if !procs.contains_key(server) {
                let cfg = self
                    .servers()
                    .into_iter()
                    .find(|s| s.name == server)
                    .with_context(|| format!("unknown mcp server: {server}"))?;
                procs.insert(server.to_string(), Self::spawn(&cfg).await?);
            }
            let res = {
                let proc = procs.get_mut(server).unwrap();
                Self::request_in(proc, method, params.clone()).await
            };
            match res {
                Ok(v) => return Ok(v),
                Err(e) => {
                    procs.remove(server);
                    if attempt == 1 {
                        return Err(e);
                    }
                }
            }
        }
        anyhow::bail!("mcp request failed")
    }

    pub async fn list_tools(&self, server: &str) -> Result<Vec<String>> {
        let result = self.request(server, "tools/list", json!({})).await?;
        let mut names = Vec::new();
        if let Some(tools) = result.get("tools").and_then(|t| t.as_array()) {
            for t in tools {
                if let Some(n) = t.get("name").and_then(|n| n.as_str()) {
                    names.push(n.to_string());
                }
            }
        }
        Ok(names)
    }

    pub async fn call_tool(&self, server: &str, tool: &str, args: Value) -> Result<Value> {
        self.request(
            server,
            "tools/call",
            json!({"name": tool, "arguments": args}),
        )
        .await
    }
}
