//! Local agent-API endpoint (SPEC_API.md, amended 2026-11-26):
//! a WebSocket server bound to 127.0.0.1 ONLY, hosted by the
//! device process. Programs on the PC authenticate with the
//! install token from the data dir's `api_token` file, then
//! submit tasks over one persistent connection and stream
//! results back:
//!
//!   -> {"type":"auth","token":"..."}
//!   <- {"type":"ready","agent_subscribed":false, ...}
//!   -> {"type":"submit","id":"..","kind":"prompt","prompt":"..",
//!       "lane":"auto"}
//!   <- {"type":"chunk","id":"..","text":".."} ...
//!   <- {"type":"escalated","id":".."}        (agent escalated)
//!   <- {"type":"done","id":"..","escalated":true,...}
//!   -> {"type":"submit","id":"..","kind":"batch","steps":[...]}
//!   <- {"type":"step","id":"..","index":0,"ok":true} ...
//!   <- {"type":"done","id":"..","kind":"batch",...}
//!   <- {"type":"error","id":"..","code":"..","message":".."}
//!
//! The backend is the Muse agent itself over the relay link
//! (Darek, 2026-11-26: "no you are the api"): prompts become
//! ApiTask frames at one of two depths ("fast" = a single
//! lightweight agent pass, "full" = a full agent turn) and the
//! agent's ApiChunk frames stream back. There is no third-party
//! model API and no API key anywhere in this design. Prompt and
//! chunk text are never audited (kind + length only).

use crate::device::{ApiEvent, Device};
use crate::protocol::{BatchStep, StepResult};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub const DEFAULT_API_PORT: u16 = 58742;
pub const DEFAULT_AGENT_TIMEOUT_S: u64 = 30;
/// B2: the full lane runs a complete agent turn before its first
/// chunk; 30 s proved too tight in live use (API_EVIDENCE.md).
/// The full lane gets its own, longer first-frame window.
pub const DEFAULT_AGENT_TIMEOUT_FULL_S: u64 = 120;
/// Env overrides (MUSE_PING_INTERVAL_S precedent).
pub const PORT_ENV: &str = "MUSE_API_PORT";
pub const AGENT_TIMEOUT_ENV: &str = "MUSE_API_AGENT_TIMEOUT_S";
pub const AGENT_TIMEOUT_FULL_ENV: &str = "MUSE_API_AGENT_TIMEOUT_FULL_S";

/// api.json as stored in the device data dir. Every field is
/// optional; a missing or malformed file yields the defaults.
#[derive(Debug, Clone, Deserialize)]
pub struct ApiConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub port: Option<u16>,
    /// Replaces the default pre-authorized batch step kinds.
    #[serde(default)]
    pub preauthorized_kinds: Option<Vec<String>>,
    /// Seconds to wait for the first agent event after a prompt
    /// submit before answering `no_agent_subscribed`.
    #[serde(default)]
    pub agent_timeout_s: Option<u64>,
    /// Same window for depth=full tasks (B2). Defaults to
    /// DEFAULT_AGENT_TIMEOUT_FULL_S when unset.
    #[serde(default)]
    pub agent_timeout_full_s: Option<u64>,
}

fn default_true() -> bool {
    true
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: None,
            preauthorized_kinds: None,
            agent_timeout_s: None,
            agent_timeout_full_s: None,
        }
    }
}

impl ApiConfig {
    pub fn load(data_dir: &Path) -> Self {
        let mut cfg: ApiConfig = std::fs::read_to_string(data_dir.join("api.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if let Ok(p) = std::env::var(PORT_ENV) {
            if let Ok(p) = p.parse::<u16>() {
                cfg.port = Some(p);
            }
        }
        if let Ok(t) = std::env::var(AGENT_TIMEOUT_ENV) {
            if let Ok(t) = t.parse::<u64>() {
                cfg.agent_timeout_s = Some(t);
            }
        }
        if let Ok(t) = std::env::var(AGENT_TIMEOUT_FULL_ENV) {
            if let Ok(t) = t.parse::<u64>() {
                cfg.agent_timeout_full_s = Some(t);
            }
        }
        cfg
    }

    /// Persist the shipped defaults as api.json when the file is
    /// absent, so the config surface is discoverable in the data
    /// dir (and SPEC_API.md criterion 10 has a stable file set).
    /// A present file is never touched.
    pub fn write_default_if_absent(data_dir: &Path) {
        let path = data_dir.join("api.json");
        if path.exists() {
            return;
        }
        let text = json!({
            "enabled": true,
            "port": DEFAULT_API_PORT,
            "preauthorized_kinds": ["wait", "scroll"],
            "agent_timeout_s": DEFAULT_AGENT_TIMEOUT_S,
            "agent_timeout_full_s": DEFAULT_AGENT_TIMEOUT_FULL_S,
        })
        .to_string();
        let _ = std::fs::write(&path, text);
    }

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_API_PORT)
    }

    pub fn agent_timeout(&self) -> Duration {
        Duration::from_secs(self.agent_timeout_s.unwrap_or(DEFAULT_AGENT_TIMEOUT_S))
    }

    /// First-frame window for a task of the given depth (B2):
    /// depth=full waits on a whole agent turn and gets the longer
    /// full-lane window; every other depth uses the fast window.
    pub fn agent_timeout_for(&self, depth: &str) -> Duration {
        if depth == "full" {
            Duration::from_secs(
                self.agent_timeout_full_s
                    .unwrap_or(DEFAULT_AGENT_TIMEOUT_FULL_S),
            )
        } else {
            self.agent_timeout()
        }
    }

    /// The effective pre-authorized step-kind set. Default:
    /// wait + scroll. uia_action is NOT in the default set: the
    /// existing UIA taxonomy does not distinguish read-only
    /// actions (focus) from mutating ones (invoke, toggle,
    /// set_value), and SPEC_API.md admits uia_action by default
    /// only when the taxonomy makes that distinction.
    pub fn preauthorized(&self) -> HashSet<String> {
        match &self.preauthorized_kinds {
            Some(kinds) => kinds.iter().cloned().collect(),
            None => ["wait".to_string(), "scroll".to_string()]
                .into_iter()
                .collect(),
        }
    }
}

/// The install token for the local endpoint: read from
/// data_dir/api_token when present, otherwise generated
/// (32 random bytes, hex) and persisted. Never audited, never
/// sent anywhere except the first frame of a local connection.
pub fn load_or_create_token(data_dir: &Path) -> String {
    let path = data_dir.join("api_token");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let token = text.trim().to_string();
        if !token.is_empty() {
            return token;
        }
    }
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::write(&path, &token);
    token
}

// ----- router (pure; the SPEC_API.md rule table) -----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Fast,
    Full,
    Auto,
}

impl Lane {
    pub fn parse(s: Option<&str>) -> Result<Lane, String> {
        match s {
            None | Some("auto") => Ok(Lane::Auto),
            Some("fast") => Ok(Lane::Fast),
            Some("full") => Ok(Lane::Full),
            Some(other) => Err(format!("unknown lane: {other}")),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Lane::Fast => "fast",
            Lane::Full => "full",
            Lane::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Execute locally on the device; the agent is not involved.
    LocalBatch,
    /// Send an ApiTask to the subscribed agent at this depth
    /// ("fast" | "full"; same backend, two depths).
    Agent { depth: &'static str },
}

/// The routing table from SPEC_API.md, in order: batch -> local
/// execution; lane=full -> depth "full"; lane=fast and auto ->
/// depth "fast" (the agent may escalate a fast task mid-answer
/// with ApiEscalate; the endpoint just keeps streaming).
pub fn route(is_batch: bool, lane: Lane) -> Route {
    if is_batch {
        return Route::LocalBatch;
    }
    match lane {
        Lane::Full => Route::Agent { depth: "full" },
        Lane::Fast | Lane::Auto => Route::Agent { depth: "fast" },
    }
}

// ----- batch pre-authorization -----

/// The wire kind of a batch step (the serde tag value).
pub fn batch_step_kind(step: &BatchStep) -> &'static str {
    match step {
        BatchStep::Click { .. } => "click",
        BatchStep::DoubleClick { .. } => "double_click",
        BatchStep::RightClick { .. } => "right_click",
        BatchStep::Type { .. } => "type",
        BatchStep::Key { .. } => "key",
        BatchStep::Scroll { .. } => "scroll",
        BatchStep::Wait { .. } => "wait",
        BatchStep::UiaAction { .. } => "uia_action",
    }
}

/// First step outside the pre-authorized set, as (index, kind).
pub fn check_preauthorized(
    steps: &[BatchStep],
    allowed: &HashSet<String>,
) -> Result<(), (usize, &'static str)> {
    for (i, step) in steps.iter().enumerate() {
        let kind = batch_step_kind(step);
        if !allowed.contains(kind) {
            return Err((i, kind));
        }
    }
    Ok(())
}

// ----- server -----

/// Start the endpoint if api.json enables it. Called by both
/// hosts (desktop app, headless agent) right where they start
/// the device runtime. Returns None when disabled.
pub fn start(device: std::sync::Arc<Device>) -> Option<tokio::task::JoinHandle<()>> {
    let cfg = ApiConfig::load(device.data_dir());
    if !cfg.enabled {
        return None;
    }
    ApiConfig::write_default_if_absent(device.data_dir());
    let token = load_or_create_token(device.data_dir());
    let audit = device.audit_log();
    Some(tokio::spawn(async move {
        let addr = format!("127.0.0.1:{}", cfg.port());
        let listener = match TcpListener::bind(&addr).await {
            Ok(l) => l,
            Err(e) => {
                let _ = audit
                    .record("device", "api_error", &format!("bind {addr} failed: {e}"))
                    .await;
                return;
            }
        };
        let _ = audit
            .record("device", "api_listen", &format!("addr={addr}"))
            .await;
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let dev = device.clone();
                    let c = cfg.clone();
                    let t = token.clone();
                    tokio::spawn(async move {
                        handle_conn(dev, c, t, stream).await;
                    });
                }
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }))
}

fn send_frame(out: &mpsc::UnboundedSender<Value>, v: Value) {
    let _ = out.send(v);
}

async fn handle_conn(
    device: std::sync::Arc<Device>,
    cfg: ApiConfig,
    token: String,
    stream: tokio::net::TcpStream,
) {
    let ws = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(_) => return,
    };
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        while let Some(v) = out_rx.recv().await {
            if sink.send(Message::Text(v.to_string().into())).await.is_err() {
                break;
            }
        }
    });

    // First frame must be the auth frame.
    let authed = match next_text(&mut stream).await {
        Some(text) => {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            v.get("type").and_then(|t| t.as_str()) == Some("auth")
                && v.get("token").and_then(|t| t.as_str()) == Some(token.as_str())
        }
        None => false,
    };
    if !authed {
        send_frame(
            &out_tx,
            json!({"type":"error","code":"unauthorized",
                   "message":"first frame must be {\"type\":\"auth\",\"token\":<api_token>}"}),
        );
        // Let the writer flush the error before the socket drops.
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(out_tx);
        writer.abort();
        return;
    }
    send_frame(
        &out_tx,
        json!({
            "type": "ready",
            "api": "muse-pc-api",
            "version": 1,
            "agent_subscribed": device.api_subscriber_live().await,
        }),
    );

    while let Some(text) = next_text(&mut stream).await {
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => {
                send_frame(
                    &out_tx,
                    json!({"type":"error","code":"bad_request","message":"frame is not JSON"}),
                );
                continue;
            }
        };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("status") => {
                send_frame(
                    &out_tx,
                    json!({
                        "type": "status",
                        "id": v.get("id").cloned().unwrap_or(Value::Null),
                        "agent_subscribed": device.api_subscriber_live().await,
                        "port": cfg.port(),
                    }),
                );
            }
            Some("submit") => {
                let dev = device.clone();
                let c = cfg.clone();
                let o = out_tx.clone();
                tokio::spawn(async move {
                    handle_submit(dev, c, v, o).await;
                });
            }
            _ => {
                send_frame(
                    &out_tx,
                    json!({"type":"error","code":"bad_request",
                           "id": v.get("id").cloned().unwrap_or(Value::Null),
                           "message":"unknown frame type"}),
                );
            }
        }
    }
    drop(out_tx);
    writer.abort();
}

/// Next text frame, skipping control frames; None when the
/// connection is over.
async fn next_text<S>(stream: &mut S) -> Option<String>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match stream.next().await {
            Some(Ok(Message::Text(t))) => return Some(t.to_string()),
            Some(Ok(Message::Close(_))) | None => return None,
            Some(Ok(_)) => continue,
            Some(Err(_)) => return None,
        }
    }
}

async fn handle_submit(
    device: std::sync::Arc<Device>,
    cfg: ApiConfig,
    submit: Value,
    out: mpsc::UnboundedSender<Value>,
) {
    let audit = device.audit_log();
    let Some(id) = submit.get("id").and_then(|i| i.as_str()).map(str::to_string) else {
        send_frame(
            &out,
            json!({"type":"error","id":null,"code":"bad_request",
                   "message":"submit requires a string id"}),
        );
        return;
    };
    let kind = match submit.get("kind").and_then(|k| k.as_str()) {
        Some(k) => k.to_string(),
        None if submit.get("steps").is_some() => "batch".to_string(),
        None if submit.get("prompt").is_some() => "prompt".to_string(),
        None => {
            send_frame(
                &out,
                json!({"type":"error","id":id,"code":"bad_request",
                       "message":"submit requires kind, or prompt/steps"}),
            );
            return;
        }
    };
    let is_batch = kind == "batch";
    if !is_batch && kind != "prompt" {
        send_frame(
            &out,
            json!({"type":"error","id":id,"code":"bad_request",
                   "message":format!("unknown submit kind: {kind}")}),
        );
        return;
    }
    let lane = match Lane::parse(submit.get("lane").and_then(|l| l.as_str())) {
        Ok(l) => l,
        Err(e) => {
            send_frame(
                &out,
                json!({"type":"error","id":id,"code":"bad_request","message":e}),
            );
            return;
        }
    };
    let prompt = submit
        .get("prompt")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let _ = audit
        .record(
            "client",
            "api_submit",
            &format!(
                "id={id} kind={kind} len={} lane={}",
                if is_batch {
                    submit
                        .get("steps")
                        .and_then(|s| s.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0)
                } else {
                    prompt.len()
                },
                lane.as_str()
            ),
        )
        .await;

    match route(is_batch, lane) {
        Route::LocalBatch => {
            run_batch(&device, &cfg, &submit, &id, &out).await;
        }
        Route::Agent { depth } => {
            run_prompt(&device, &cfg, &id, &prompt, depth, &out).await;
        }
    }
}

async fn run_batch(
    device: &std::sync::Arc<Device>,
    cfg: &ApiConfig,
    submit: &Value,
    id: &str,
    out: &mpsc::UnboundedSender<Value>,
) {
    let audit = device.audit_log();
    let steps: Vec<BatchStep> = match submit
        .get("steps")
        .cloned()
        .and_then(|s| serde_json::from_value(s).ok())
    {
        Some(s) => s,
        None => {
            send_frame(
                out,
                json!({"type":"error","id":id,"code":"bad_request",
                       "message":"batch steps do not parse as BatchStep list"}),
            );
            return;
        }
    };
    // Pre-authorization: rejected whole, nothing executes.
    if let Err((index, kind)) = check_preauthorized(&steps, &cfg.preauthorized()) {
        send_frame(
            out,
            json!({"type":"error","id":id,"code":"batch_rejected",
                   "step_index":index,"kind":kind,
                   "message":format!("step {index} kind {kind} is not pre-authorized for local API batches")}),
        );
        let _ = audit
            .record(
                "device",
                "api_batch_rejected",
                &format!("id={id} step={index} kind={kind}"),
            )
            .await;
        return;
    }
    let out_cb = out.clone();
    let id_cb = id.to_string();
    let mut on_step = move |index: usize, r: &StepResult| {
        send_frame(
            &out_cb,
            json!({"type":"step","id":id_cb,"index":index,"ok":r.ok,"error":r.error}),
        );
    };
    match device.api_run_batch(id, steps, &mut on_step).await {
        Ok(outcome) => {
            send_frame(
                out,
                json!({"type":"done","id":id,"kind":"batch",
                       "steps_executed": outcome.results.len(),
                       "failed_index": outcome.failed_index,
                       "error": outcome.error}),
            );
            let _ = audit
                .record(
                    "device",
                    "api_done",
                    &format!(
                        "id={id} kind=batch steps={} failed_index={:?}",
                        outcome.results.len(),
                        outcome.failed_index
                    ),
                )
                .await;
        }
        Err(reason) => {
            send_frame(
                out,
                json!({"type":"error","id":id,"code":"batch_refused","message":reason}),
            );
            let _ = audit
                .record(
                    "device",
                    "api_error",
                    &format!("id={id} code=batch_refused"),
                )
                .await;
        }
    }
}

/// One prompt task: register with the device, broadcast the
/// ApiTask, and stream the agent's events to the local caller.
/// The no-agent timeout applies to the FIRST event only; once
/// the agent is answering, a full turn may take as long as it
/// takes.
async fn run_prompt(
    device: &std::sync::Arc<Device>,
    cfg: &ApiConfig,
    id: &str,
    prompt: &str,
    depth: &'static str,
    out: &mpsc::UnboundedSender<Value>,
) {
    let audit = device.audit_log();
    let started = Instant::now();
    let mut rx = device.api_run_task(id, prompt, depth).await;
    let mut first_chunk_ms: Option<u128> = None;
    let mut chunks = 0usize;
    let mut escalated = false;
    let mut first = true;
    loop {
        let event = if first {
            match tokio::time::timeout(cfg.agent_timeout_for(depth), rx.recv()).await {
                Ok(Some(ev)) => ev,
                _ => {
                    device.api_cancel_task(id).await;
                    send_frame(
                        out,
                        json!({"type":"error","id":id,"code":"no_agent_subscribed",
                               "message":"no agent is subscribed to API tasks on this link"}),
                    );
                    let _ = audit
                        .record(
                            "device",
                            "api_error",
                            &format!("id={id} code=no_agent_subscribed"),
                        )
                        .await;
                    return;
                }
            }
        } else {
            match rx.recv().await {
                Some(ev) => ev,
                None => {
                    // Waiter dropped without a Done: the task
                    // was cancelled device-side.
                    send_frame(
                        out,
                        json!({"type":"error","id":id,"code":"agent_gone",
                               "message":"the agent stream closed before completing the task"}),
                    );
                    let _ = audit
                        .record(
                            "device",
                            "api_error",
                            &format!("id={id} code=agent_gone"),
                        )
                        .await;
                    return;
                }
            }
        };
        first = false;
        match event {
            ApiEvent::Chunk(text) => {
                if first_chunk_ms.is_none() {
                    first_chunk_ms = Some(started.elapsed().as_millis());
                }
                chunks += 1;
                send_frame(out, json!({"type":"chunk","id":id,"text":text}));
            }
            ApiEvent::Escalate => {
                escalated = true;
                send_frame(out, json!({"type":"escalated","id":id}));
                let _ = audit
                    .record(
                        "device",
                        "api_escalated",
                        &format!("id={id} depth={depth}"),
                    )
                    .await;
            }
            ApiEvent::Done(text) => {
                if let Some(text) = text {
                    if first_chunk_ms.is_none() {
                        first_chunk_ms = Some(started.elapsed().as_millis());
                    }
                    chunks += 1;
                    send_frame(out, json!({"type":"chunk","id":id,"text":text}));
                }
                let total_ms = started.elapsed().as_millis();
                send_frame(
                    out,
                    json!({"type":"done","id":id,"kind":"prompt","depth":depth,
                           "escalated":escalated,
                           "first_chunk_ms": first_chunk_ms,"total_ms": total_ms,
                           "chunks": chunks}),
                );
                let _ = audit
                    .record(
                        "device",
                        "api_done",
                        &format!(
                            "id={id} kind=prompt depth={depth} escalated={escalated} first_chunk_ms={first_chunk_ms:?} total_ms={total_ms} chunks={chunks}"
                        ),
                    )
                    .await;
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::BatchStep;

    #[test]
    fn router_table() {
        // Batch beats every lane.
        assert_eq!(route(true, Lane::Fast), Route::LocalBatch);
        assert_eq!(route(true, Lane::Full), Route::LocalBatch);
        assert_eq!(route(true, Lane::Auto), Route::LocalBatch);
        // lane=full -> depth "full".
        assert_eq!(
            route(false, Lane::Full),
            Route::Agent { depth: "full" }
        );
        // lane=fast and auto -> depth "fast".
        assert_eq!(
            route(false, Lane::Fast),
            Route::Agent { depth: "fast" }
        );
        assert_eq!(
            route(false, Lane::Auto),
            Route::Agent { depth: "fast" }
        );
    }

    #[test]
    fn lane_parse() {
        assert_eq!(Lane::parse(None), Ok(Lane::Auto));
        assert_eq!(Lane::parse(Some("auto")), Ok(Lane::Auto));
        assert_eq!(Lane::parse(Some("fast")), Ok(Lane::Fast));
        assert_eq!(Lane::parse(Some("full")), Ok(Lane::Full));
        assert!(Lane::parse(Some("agent")).is_err());
        assert!(Lane::parse(Some("turbo")).is_err());
    }

    #[test]
    fn preauthorized_defaults_and_check() {
        let cfg = ApiConfig::default();
        let allowed = cfg.preauthorized();
        assert!(allowed.contains("wait"));
        assert!(allowed.contains("scroll"));
        // uia_action excluded by default (no read-only split in
        // the UIA taxonomy); clicks/keys/type excluded too.
        assert!(!allowed.contains("uia_action"));
        assert!(!allowed.contains("click"));
        let ok_steps = vec![
            BatchStep::Wait { ms: 10 },
            BatchStep::Scroll {
                x: 1,
                y: 2,
                delta: -3,
            },
        ];
        assert!(check_preauthorized(&ok_steps, &allowed).is_ok());
        let bad_steps = vec![
            BatchStep::Wait { ms: 10 },
            BatchStep::Key {
                keys: "enter".into(),
            },
        ];
        assert_eq!(
            check_preauthorized(&bad_steps, &allowed),
            Err((1, "key"))
        );
        // Config replaces the default set wholesale.
        let cfg2 = ApiConfig {
            preauthorized_kinds: Some(vec!["wait".into(), "key".into()]),
            ..Default::default()
        };
        assert!(check_preauthorized(&bad_steps, &cfg2.preauthorized()).is_ok());
    }

    #[test]
    fn token_load_or_create() {
        let dir = std::env::temp_dir().join(format!(
            "muse-api-test-token-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t1 = load_or_create_token(&dir);
        assert_eq!(t1.len(), 64);
        let t2 = load_or_create_token(&dir);
        assert_eq!(t1, t2, "token persists across loads");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn api_config_defaults() {
        let cfg = ApiConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.port(), DEFAULT_API_PORT);
        assert_eq!(
            cfg.agent_timeout(),
            Duration::from_secs(DEFAULT_AGENT_TIMEOUT_S)
        );
    }

    #[test]
    fn full_lane_first_frame_window_is_longer_and_configurable() {
        // B2: defaults are fast=30s, full=120s.
        let cfg = ApiConfig::default();
        assert_eq!(
            cfg.agent_timeout_for("fast"),
            Duration::from_secs(DEFAULT_AGENT_TIMEOUT_S)
        );
        assert_eq!(
            cfg.agent_timeout_for("full"),
            Duration::from_secs(DEFAULT_AGENT_TIMEOUT_FULL_S)
        );
        assert!(cfg.agent_timeout_for("full") > cfg.agent_timeout_for("fast"));
        // api.json can tune each lane independently.
        let cfg: ApiConfig = serde_json::from_str(
            r#"{"agent_timeout_s": 3, "agent_timeout_full_s": 8}"#,
        )
        .unwrap();
        assert_eq!(cfg.agent_timeout_for("fast"), Duration::from_secs(3));
        assert_eq!(cfg.agent_timeout_for("full"), Duration::from_secs(8));
        // An old api.json without the new field still parses and
        // falls back to the full-lane default.
        let cfg: ApiConfig =
            serde_json::from_str(r#"{"agent_timeout_s": 3}"#).unwrap();
        assert_eq!(
            cfg.agent_timeout_for("full"),
            Duration::from_secs(DEFAULT_AGENT_TIMEOUT_FULL_S)
        );
    }
}
