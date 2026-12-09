//! The device runtime: owns the relay connection, gates every
//! request on the kill switch and the user's tiers, executes, and
//! audits on-device. Used by the headless agent (dev harness) and
//! by the Tauri app (product), which differ only in how they render
//! DeviceEvents.
//!
//! Ask-tier requests create a pending approval and wait WITHOUT
//! blocking the socket read loop: every gated request runs in its
//! own spawned task (Phase 2 approvals, SPEC_PHASE2_APPROVALS.md).

use crate::audit::AuditLog;
use crate::exec::ExecEvent;
use crate::mcp::McpHost;
use crate::procs::ProcRegistry;
use crate::protocol::{Decision, Msg};
use crate::tiers::{Capability, Tier, Tiers};
use crate::{files, LinkState};
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceEvent {
    Connected,
    Disconnected,
    ExecStarted { id: String, cmd: String },
    ExecOutput { id: String, stream: String, data: String },
    ExecDone { id: String, exit_code: Option<i32>, timed_out: bool },
    Refused { id: Option<String>, reason: String },
    PausedChanged { paused: bool },
    FileOp { action: String, detail: String },
    ApprovalRequested {
        approval_id: String,
        request_id: String,
        capability: String,
        detail: String,
    },
    ApprovalResolved {
        approval_id: String,
        decision: String,
    },
    PairingCode {
        code: String,
    },
}

pub type EventSink = Arc<dyn Fn(DeviceEvent) + Send + Sync>;

/// Liveness cadence for the device's relay connection.
///
/// The 2026-11-21 incident: the PC app showed "connection error"
/// for ~3 hours while its process stayed alive and its TCP socket
/// to the relay still read Established locally. The connection was
/// half-open (the path died silently), and the old read loop had
/// no liveness mechanism at all: no outbound WebSocket pings, no
/// read deadline, so `stream.next()` awaited forever and the
/// reconnect loop in `run()` never fired.
///
/// The fix makes silence fatal. The device sends a WebSocket Ping
/// every PING_INTERVAL_S seconds; the relay (Cloudflare edge and
/// the Rust relay alike) answers protocol pings with Pongs without
/// any application traffic. ANY inbound frame (data, Pong, Ping)
/// resets the read deadline; if nothing arrives within
/// READ_DEADLINE_S the session is torn down and `run()` reconnects.
/// 25 s ping keeps the path warm well inside typical middlebox
/// idle timeouts; 75 s deadline tolerates two lost pongs and still
/// bounds a silent death to ~75 s instead of hours. A config value
/// of 0 selects these defaults (tests override with small values).
pub const DEFAULT_PING_INTERVAL_S: u64 = 25;
pub const DEFAULT_READ_DEADLINE_S: u64 = 75;
/// Built-in relay endpoint (Cloudflare). Env `MUSE_RELAY_URL`
/// overrides. Until 2026-12-06 the fallback was a local relay at
/// 127.0.0.1:8787, so any launch without env (plain shortcut) retried
/// a dead local address forever and never reached the real relay.
pub const DEFAULT_RELAY_URL: &str = "wss://muse-pc-relay.darekanderson.workers.dev";
/// Built-in link id. Env `MUSE_LINK_ID` overrides.
pub const DEFAULT_LINK_ID: &str = "dev-link";

#[derive(Debug, Clone)]
pub struct DeviceConfig {
    pub relay_url: String,
    pub link_id: String,
    pub token: String,
    pub device_name: String,
    pub data_dir: PathBuf,
    pub approval_timeout_s: u64,
    /// WebSocket ping cadence for the relay connection; 0 = default.
    pub ping_interval_s: u64,
    /// Max silence from the relay before the session is declared
    /// half-open and reconnected; 0 = default.
    pub read_deadline_s: u64,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            relay_url: DEFAULT_RELAY_URL.into(),
            link_id: DEFAULT_LINK_ID.into(),
            // No default credential: an empty token is rejected by
            // Device::new with a clear configuration error. Callers
            // must supply the relay token explicitly (MUSE_LINK_TOKEN).
            token: String::new(),
            device_name: "DEV-PC".into(),
            data_dir: PathBuf::from(".muse-pc"),
            approval_timeout_s: 120,
            ping_interval_s: DEFAULT_PING_INTERVAL_S,
            read_deadline_s: DEFAULT_READ_DEADLINE_S,
        }
    }
}

/// Build the relay connect URL with the `link` query param.
///
/// tokio-tungstenite's `connect_async` on a pathless URL like
/// `ws://127.0.0.1:8793?link=dev-link` emits the request line
/// `GET ?link=dev-link HTTP/1.1` (no leading "/" in the request
/// target). Strict HTTP servers (Cloudflare workerd/edge) reject
/// it with 400 Bad Request; the lenient Rust relay accepted it,
/// hiding the bug. Ensuring a "/" path before the query fixes it.
pub fn relay_connect_url(relay_url: &str, link_id: &str) -> String {
    if link_id.is_empty() || relay_url.contains("link=") {
        return relay_url.to_string();
    }
    let (head, tail) = match relay_url.split_once('?') {
        Some((h, t)) => (h.to_string(), Some(t.to_string())),
        None => (relay_url.to_string(), None),
    };
    let mut head = head;
    if let Some((_scheme, rest)) = head.split_once("://") {
        if !rest.contains('/') {
            head.push('/');
        }
    }
    match tail {
        None => format!("{head}?link={link_id}"),
        Some(t) if t.is_empty() => format!("{head}?link={link_id}"),
        Some(t) => format!("{head}?{t}&link={link_id}"),
    }
}

/// Outcome of a fully executed batch (batch_core): one result
/// per EXECUTED step, plus the failing index and its error when
/// execution stopped early.
#[derive(Debug, Clone)]
pub struct BatchOutcome {
    pub results: Vec<crate::protocol::StepResult>,
    pub failed_index: Option<usize>,
    pub error: Option<String>,
}

/// A pending approval as exposed to local surfaces (Tauri).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingApproval {
    pub approval_id: String,
    pub request_id: String,
    pub capability: String,
    pub detail: String,
}

struct PendingEntry {
    request_id: String,
    capability: String,
    detail: String,
    tx: oneshot::Sender<Decision>,
}

pub struct Device {
    cfg: DeviceConfig,
    state: LinkState,
    tiers: RwLock<Tiers>,
    audit: Arc<AuditLog>,
    events: EventSink,
    pending: Mutex<HashMap<String, PendingEntry>>,
    out_sender: Mutex<Option<mpsc::UnboundedSender<String>>>,
    pubkey: Option<String>,
    /// Current pairing code; rotates after every completed pairing
    /// (Slice E), so the field is interior-mutable.
    pairing_code: std::sync::RwLock<String>,
    /// Pinned paired-client pubkey (Slice E frame signing), set by
    /// the relay's ClientKey frame. While a pin exists, only signed
    /// request frames are accepted.
    client_pin: RwLock<Option<String>>,
    key_generated: AtomicBool,
    key_events_audited: AtomicBool,
    procs: Arc<ProcRegistry>,
    mcp: Arc<McpHost>,
    /// Local-API task waiters (SPEC_API.md): api task id -> the
    /// channel the agent's ApiChunk / ApiEscalate / ApiResult
    /// frames stream into. The API server registers here before
    /// the ApiTask frame goes out.
    api_waiters: Mutex<HashMap<String, mpsc::UnboundedSender<ApiEvent>>>,
    /// Lease expiry of the most recent ApiSubscribe (an agent is
    /// considered subscribed until this instant; subscribers
    /// heartbeat well inside it). Informational: task success is
    /// decided by agent frames arriving, not by the lease.
    api_subscribed_until: Mutex<Option<std::time::Instant>>,
}

/// One agent-side event for a local-API task, delivered to the
/// waiting endpoint connection in arrival order.
#[derive(Debug, Clone)]
pub enum ApiEvent {
    /// A streamed answer chunk (ApiChunk frame).
    Chunk(String),
    /// The agent escalated this task to a full turn (ApiEscalate
    /// frame); the stream continues under the same task id.
    Escalate,
    /// The final frame (ApiResult): optional trailing text,
    /// delivered as a last chunk before the task completes.
    Done(Option<String>),
}

/// How long an ApiSubscribe lease lasts. Subscribing clients
/// re-send at least twice per lease (the CLI heartbeats at 30 s).
pub const API_SUBSCRIBE_LEASE_S: u64 = 90;

/// Device Ed25519 keypair (DESIGN s6): loaded from
/// data_dir/device.key (hex, 32 secret bytes) or generated and
/// persisted on first run. The secret is never logged or audited;
/// the audit records only the pubkey fingerprint (first 16 hex
/// chars of the pubkey). Returns (pubkey_hex, generated).
fn load_or_create_keypair(data_dir: &std::path::Path) -> (Option<String>, bool) {
    use ed25519_dalek::SigningKey;
    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn from_hex(s: &str) -> Option<Vec<u8>> {
        if s.len() % 2 != 0 {
            return None;
        }
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
            .collect()
    }
    let path = data_dir.join("device.key");
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Some(bytes) = from_hex(text.trim()) {
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                let sk = SigningKey::from_bytes(&arr);
                return (Some(to_hex(&sk.verifying_key().to_bytes())), false);
            }
        }
    }
    let sk = SigningKey::generate(&mut rand::rngs::OsRng);
    let _ = std::fs::write(&path, to_hex(&sk.to_bytes()));
    (Some(to_hex(&sk.verifying_key().to_bytes())), true)
}

fn gen_pairing_code() -> String {
    use rand::RngCore;
    format!("{:06}", rand::rngs::OsRng.next_u32() % 1_000_000)
}

impl Device {
    pub fn new(mut cfg: DeviceConfig, events: EventSink) -> Result<Arc<Self>> {
        if cfg.token.is_empty() {
            anyhow::bail!(
                "relay token not configured: set the MUSE_LINK_TOKEN environment variable"
            );
        }
        std::fs::create_dir_all(&cfg.data_dir)?;
        let tiers = std::fs::read_to_string(cfg.data_dir.join("tiers.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let (pubkey, generated) = load_or_create_keypair(&cfg.data_dir);
        if cfg.link_id.is_empty() {
            if let Some(pk) = &pubkey {
                cfg.link_id = crate::keys::derive_link_id(pk);
            }
        }
        let pairing_code = gen_pairing_code();
        let pairing = serde_json::json!({"code": pairing_code, "link_id": cfg.link_id});
        let _ = std::fs::write(
            cfg.data_dir.join("pairing.json"),
            serde_json::to_string(&pairing).unwrap_or_default(),
        );
        let mcp = Arc::new(McpHost::new(&cfg.data_dir));
        let device = Arc::new(Self {
            audit: Arc::new(AuditLog::new(&cfg.data_dir)),
            cfg,
            state: LinkState::new(),
            tiers: RwLock::new(tiers),
            events,
            pending: Mutex::new(HashMap::new()),
            out_sender: Mutex::new(None),
            pubkey,
            pairing_code: std::sync::RwLock::new(pairing_code.clone()),
            client_pin: RwLock::new(None),
            key_generated: AtomicBool::new(generated),
            key_events_audited: AtomicBool::new(false),
            procs: ProcRegistry::new(),
            mcp,
            api_waiters: Mutex::new(HashMap::new()),
            api_subscribed_until: Mutex::new(None),
        });
        (device.events)(DeviceEvent::PairingCode { code: pairing_code });
        Ok(device)
    }

    pub fn device_name(&self) -> &str {
        &self.cfg.device_name
    }
    pub fn link_id(&self) -> &str {
        &self.cfg.link_id
    }
    pub fn is_paused(&self) -> bool {
        self.state.is_paused()
    }
    pub fn pubkey(&self) -> Option<&str> {
        self.pubkey.as_deref()
    }
    pub fn pairing_code(&self) -> String {
        self.pairing_code
            .read()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    /// Rotate the pairing code after a completed pairing (Slice E):
    /// fresh code, fresh pairing.json, audit (link_id only, never
    /// the code), console event, and a PairingCode frame so the
    /// relay adopts the new expected code immediately.
    async fn rotate_pairing_code(self: &Arc<Self>, out: &mpsc::UnboundedSender<String>) {
        let code = gen_pairing_code();
        if let Ok(mut cur) = self.pairing_code.write() {
            *cur = code.clone();
        }
        let pairing = serde_json::json!({"code": code, "link_id": self.cfg.link_id});
        let _ = tokio::fs::write(
            self.cfg.data_dir.join("pairing.json"),
            serde_json::to_string(&pairing).unwrap_or_default(),
        )
        .await;
        let _ = self
            .audit
            .record(
                "device",
                "pairing_code_issued",
                &format!("link_id={}", self.cfg.link_id),
            )
            .await;
        (self.events)(DeviceEvent::PairingCode { code: code.clone() });
        send(out, &Msg::PairingCode { code });
    }

    pub async fn set_paused(self: &Arc<Self>, paused: bool, actor: &str) {
        self.state.set_paused(paused);
        let _ = self
            .audit
            .record(actor, "set_paused", &paused.to_string())
            .await;
        (self.events)(DeviceEvent::PausedChanged { paused });
    }

    // ----- local API surface (SPEC_API.md) -----

    /// The device data dir (config files, audit log, keys).
    pub fn data_dir(&self) -> &std::path::Path {
        &self.cfg.data_dir
    }

    /// The device audit log (shared with the API server, which
    /// records endpoint events in the same JSONL).
    pub fn audit_log(&self) -> Arc<AuditLog> {
        self.audit.clone()
    }

    /// Whether an agent subscription lease is currently live.
    pub async fn api_subscriber_live(&self) -> bool {
        match *self.api_subscribed_until.lock().await {
            Some(until) => until > std::time::Instant::now(),
            None => false,
        }
    }

    /// Record an ApiSubscribe: refresh the lease and audit it.
    async fn api_subscribe(&self, id: &str) {
        *self.api_subscribed_until.lock().await =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(API_SUBSCRIBE_LEASE_S));
        let _ = self
            .audit
            .record(
                "client",
                "api_subscribe",
                &format!("id={id} lease_s={API_SUBSCRIBE_LEASE_S}"),
            )
            .await;
    }

    /// Deliver one agent event to a task waiter. Returns true
    /// when a waiter was matched. The waiter is dropped on Done.
    /// Chunk/escalate text is never audited (length only), the
    /// same rule as prompt text.
    async fn api_deliver(&self, id: &str, event: ApiEvent) -> bool {
        let (action, len, is_done) = match &event {
            ApiEvent::Chunk(t) => ("api_chunk", t.len(), false),
            ApiEvent::Escalate => ("api_escalate", 0, false),
            ApiEvent::Done(t) => ("api_result", t.as_deref().map_or(0, str::len), true),
        };
        let waiter = {
            let mut waiters = self.api_waiters.lock().await;
            if is_done {
                waiters.remove(id)
            } else {
                waiters.get(id).cloned()
            }
        };
        let matched = waiter.is_some();
        let _ = self
            .audit
            .record(
                "client",
                action,
                &format!("id={id} len={len} matched={matched}"),
            )
            .await;
        match waiter {
            Some(tx) => tx.send(event).is_ok(),
            None => false,
        }
    }

    /// Drop a task waiter without completing it (the endpoint
    /// gave up waiting, e.g. no agent event inside the timeout).
    pub async fn api_cancel_task(&self, id: &str) {
        self.api_waiters.lock().await.remove(id);
    }

    /// Route one local-API prompt to a subscribed agent
    /// (SPEC_API.md): register the waiter, broadcast the ApiTask
    /// frame on the current relay session, and return the event
    /// stream the agent's frames will arrive on. The endpoint
    /// applies the no-agent timeout to the FIRST event: no
    /// subscriber, or a subscriber that never replies — the
    /// transport cannot distinguish the two and the spec names
    /// both `no_agent_subscribed`.
    pub async fn api_run_task(
        &self,
        id: &str,
        prompt: &str,
        depth: &str,
    ) -> mpsc::UnboundedReceiver<ApiEvent> {
        let (tx, rx) = mpsc::unbounded_channel::<ApiEvent>();
        self.api_waiters
            .lock()
            .await
            .insert(id.to_string(), tx);
        let _ = self
            .audit
            .record(
                "device",
                "api_task",
                &format!("id={id} depth={depth} len={}", prompt.len()),
            )
            .await;
        if let Some(out) = self.out_sender.lock().await.clone() {
            send(
                &out,
                &Msg::ApiTask {
                    id: id.to_string(),
                    prompt: prompt.to_string(),
                    depth: depth.to_string(),
                },
            );
        }
        rx
    }

    // ----- tiers -----

    async fn persist_tiers(&self) {
        let text = {
            let tiers = self.tiers.read().await;
            serde_json::to_string(&*tiers).unwrap_or_default()
        };
        let _ = tokio::fs::write(self.cfg.data_dir.join("tiers.json"), text).await;
    }

    pub async fn get_tiers(&self) -> Tiers {
        self.tiers.read().await.clone()
    }

    pub async fn set_tier(&self, cap: Capability, tier: Tier) {
        self.tiers.write().await.set(cap, tier);
        self.persist_tiers().await;
    }

    // ----- approvals -----

    pub async fn pending_approvals(&self) -> Vec<PendingApproval> {
        let pending = self.pending.lock().await;
        let mut out: Vec<PendingApproval> = pending
            .iter()
            .map(|(approval_id, e)| PendingApproval {
                approval_id: approval_id.clone(),
                request_id: e.request_id.clone(),
                capability: e.capability.clone(),
                detail: e.detail.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.approval_id.cmp(&b.approval_id));
        out
    }

    /// Resolve a pending approval. Single resolver used by both the
    /// relay ApprovalDecision frame and local (Tauri) callers:
    /// removes the entry, persists tiers on approve-always, audits,
    /// emits + broadcasts ApprovalResolved, then wakes the gate.
    pub async fn decide_approval(&self, approval_id: &str, decision: Decision) -> bool {
        let entry = {
            let mut pending = self.pending.lock().await;
            pending.remove(approval_id)
        };
        let Some(entry) = entry else { return false };
        if decision == Decision::ApproveAlways {
            if let Some(cap) = Capability::from_str(&entry.capability) {
                self.set_tier(cap, Tier::Allow).await;
            }
        }
        let detail = format!(
            "capability={} scope={} detail={}",
            entry.capability,
            match decision {
                Decision::ApproveOnce => "once",
                Decision::ApproveAlways => "always",
                Decision::Deny => "none",
            },
            entry.detail
        );
        match decision {
            Decision::Deny => {
                let _ = self.audit.record("user", "approval_denied", &detail).await;
            }
            _ => {
                let _ = self.audit.record("user", "approval_approved", &detail).await;
            }
        }
        (self.events)(DeviceEvent::ApprovalResolved {
            approval_id: approval_id.to_string(),
            decision: decision.as_str().to_string(),
        });
        if let Some(out) = self.out_sender.lock().await.clone() {
            send(
                &out,
                &Msg::ApprovalResolved {
                    approval_id: approval_id.to_string(),
                    decision: decision.as_str().to_string(),
                },
            );
        }
        let _ = entry.tx.send(decision);
        true
    }

    /// Gate a request on pause + tiers. Ask creates a pending
    /// approval, notifies clients/console, and waits for a decision
    /// (or the approval timeout) without blocking the read loop:
    /// callers always run this inside a spawned per-request task.
    async fn gate_approval(
        &self,
        cap: Capability,
        request_id: &str,
        detail: &str,
        out: &mpsc::UnboundedSender<String>,
    ) -> Result<(), String> {
        if self.state.is_paused() {
            return Err("refused: link is paused on this PC (kill switch)".into());
        }
        // Bind the tier in a block so the read guard drops BEFORE
        // any approval wait: a match-scrutinee temporary would live
        // for the whole match and deadlock approve-always, whose
        // decide path needs the tiers write lock (set_tier).
        let tier = { self.tiers.read().await.get(cap) };
        match tier {
            Tier::Allow => Ok(()),
            Tier::Never => Err(format!(
                "refused: {cap:?} is set to Never on this PC"
            )),
            Tier::Ask => {
                let approval_id = crate::new_id("appr");
                let (tx, rx) = oneshot::channel::<Decision>();
                self.pending.lock().await.insert(
                    approval_id.clone(),
                    PendingEntry {
                        request_id: request_id.to_string(),
                        capability: cap.as_str().to_string(),
                        detail: detail.to_string(),
                        tx,
                    },
                );
                let _ = self
                    .audit
                    .record(
                        "device",
                        "approval_requested",
                        &format!("capability={} detail={}", cap.as_str(), detail),
                    )
                    .await;
                (self.events)(DeviceEvent::ApprovalRequested {
                    approval_id: approval_id.clone(),
                    request_id: request_id.to_string(),
                    capability: cap.as_str().to_string(),
                    detail: detail.to_string(),
                });
                send(
                    out,
                    &Msg::ApprovalRequest {
                        approval_id: approval_id.clone(),
                        request_id: request_id.to_string(),
                        capability: cap.as_str().to_string(),
                        detail: detail.to_string(),
                    },
                );
                let timeout_s = if self.cfg.approval_timeout_s == 0 {
                    120
                } else {
                    self.cfg.approval_timeout_s
                };
                // On timeout, only the side that removes the pending
                // entry owns the resolution: if decide_approval
                // already removed it, a decision is in flight (its
                // audits/persist run before the oneshot fires), so
                // grace-wait briefly for it instead of double-auditing
                // a timeout.
                let mut rx = rx;
                let outcome = match tokio::time::timeout(
                    std::time::Duration::from_secs(timeout_s),
                    &mut rx,
                )
                .await
                {
                    Ok(r) => Some(r),
                    Err(_) => {
                        let won = self
                            .pending
                            .lock()
                            .await
                            .remove(&approval_id)
                            .is_some();
                        if won {
                            None
                        } else {
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(5),
                                &mut rx,
                            )
                            .await
                            {
                                Ok(r) => Some(r),
                                Err(_) => None,
                            }
                        }
                    }
                };
                match outcome {
                    Some(Ok(Decision::Deny)) => {
                        Err("refused: approval denied by user".into())
                    }
                    Some(Ok(_)) => Ok(()),
                    Some(Err(_)) => Err("refused: approval channel closed".into()),
                    None => {
                        self.pending.lock().await.remove(&approval_id);
                        let _ = self
                            .audit
                            .record(
                                "device",
                                "approval_timeout",
                                &format!(
                                    "capability={} detail={}",
                                    cap.as_str(),
                                    detail
                                ),
                            )
                            .await;
                        (self.events)(DeviceEvent::ApprovalResolved {
                            approval_id: approval_id.clone(),
                            decision: "timeout".to_string(),
                        });
                        send(
                            out,
                            &Msg::ApprovalResolved {
                                approval_id,
                                decision: "timeout".to_string(),
                            },
                        );
                        Err("refused: approval timed out".into())
                    }
                }
            }
        }
    }

    async fn refuse(&self, out: &mpsc::UnboundedSender<String>, id: &str, reason: String) {
        let _ = self.audit.record("device", "exec_refused", &reason).await;
        (self.events)(DeviceEvent::Refused {
            id: Some(id.to_string()),
            reason: reason.clone(),
        });
        send(
            out,
            &Msg::Error {
                id: Some(id.to_string()),
                message: reason,
                code: None,
            },
        );
    }

    /// Connect and serve, reconnecting with backoff until stopped.
    pub async fn run(self: Arc<Self>) {
        if !self.key_events_audited.swap(true, Ordering::SeqCst) {
            if let Some(pk) = &self.pubkey {
                let fp: String = pk.chars().take(16).collect();
                let action = if self.key_generated.load(Ordering::SeqCst) {
                    "device_key_generated"
                } else {
                    "device_key_loaded"
                };
                let _ = self.audit.record("device", action, &format!("pubkey_fp={fp}")).await;
            }
            let _ = self
                .audit
                .record("device", "pairing_code_issued", &format!("link_id={}", self.cfg.link_id))
                .await;
        }
        let _ = self
            .audit
            .record("device", "agent_start", &self.cfg.device_name)
            .await;
        loop {
            match self.serve_once().await {
                Ok(()) => {
                    crate::health::record(&self.cfg.data_dir, "disconnected", "session closed");
                    (self.events)(DeviceEvent::Disconnected)
                }
                Err(e) => {
                    let _ = self
                        .audit
                        .record("device", "link_error", &e.to_string())
                        .await;
                    crate::health::record(&self.cfg.data_dir, "disconnected", &e.to_string());
                    (self.events)(DeviceEvent::Disconnected);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    async fn serve_once(self: &Arc<Self>) -> Result<()> {
        crate::ensure_crypto_provider();
        let relay_url = relay_connect_url(&self.cfg.relay_url, &self.cfg.link_id);
        let (ws, _) = tokio_tungstenite::connect_async(&relay_url).await?;
        let (sink, mut stream) = ws.split();
        // The sink is shared between the writer task (application
        // frames) and the ping task (liveness probes); sends are
        // short, so a mutex costs nothing and keeps one ordered
        // writer to the socket.
        let sink = Arc::new(Mutex::new(sink));
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        *self.out_sender.lock().await = Some(out_tx.clone());
        let writer_sink = sink.clone();
        let writer = tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if writer_sink
                    .lock()
                    .await
                    .send(Message::Text(text.into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let ping_interval = std::time::Duration::from_secs(if self.cfg.ping_interval_s == 0 {
            DEFAULT_PING_INTERVAL_S
        } else {
            self.cfg.ping_interval_s
        });
        let read_deadline = std::time::Duration::from_secs(if self.cfg.read_deadline_s == 0 {
            DEFAULT_READ_DEADLINE_S
        } else {
            self.cfg.read_deadline_s
        });
        let ping_sink = sink.clone();
        let ping_task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(ping_interval);
            tick.tick().await; // consume the immediate first tick
            loop {
                tick.tick().await;
                if ping_sink
                    .lock()
                    .await
                    .send(Message::Ping(Vec::new().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        send(
            &out_tx,
            &Msg::Hello {
                role: "device".into(),
                link_id: self.cfg.link_id.clone(),
                token: self.cfg.token.clone(),
                device_name: Some(self.cfg.device_name.clone()),
                pubkey: self.pubkey.clone(),
                pairing_code: Some(self.pairing_code()),
                client_pubkey: None,
            },
        );
        let _ = self
            .audit
            .record("device", "link_connected", &self.cfg.relay_url)
            .await;
        crate::health::record(&self.cfg.data_dir, "connected", "");
        (self.events)(DeviceEvent::Connected);
        // Read loop with a liveness deadline (see the constants at
        // DeviceConfig): every frame, data or control, proves the
        // path is alive; silence past the deadline means the
        // connection is half-open, so the session ends with an
        // error and run() reconnects. A Close frame ends the
        // session promptly; a stream error ends it with the error.
        let mut session_err: Option<anyhow::Error> = None;
        loop {
            match next_frame(&mut stream, read_deadline).await {
                FrameOutcome::Text(text) => {
                    if let Ok(parsed) = serde_json::from_str::<Msg>(&text) {
                        self.handle(parsed, &out_tx).await;
                    }
                }
                FrameOutcome::Liveness => {}
                FrameOutcome::Closed => break,
                FrameOutcome::Dead => {
                    session_err = Some(anyhow::anyhow!(
                        "liveness: no frame from relay within {}s; \
                         assuming half-open connection",
                        read_deadline.as_secs()
                    ));
                    break;
                }
                FrameOutcome::StreamError(e) => {
                    session_err = Some(e.into());
                    break;
                }
            }
        }
        *self.out_sender.lock().await = None;
        writer.abort();
        ping_task.abort();
        match session_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Entry point for every inbound frame. Slice E signing gate:
    /// relay control frames (ClientKey / PairingCompleted) are
    /// handled here; Signed envelopes are verified against the
    /// pinned client key and unwrapped; while a pin exists, any
    /// unsigned request frame is refused. Everything else falls
    /// through to handle_inner.
    async fn handle(self: &Arc<Self>, msg: Msg, out: &mpsc::UnboundedSender<String>) {
        match msg {
            Msg::ClientKey { pubkey } => {
                match &pubkey {
                    Some(pk) => {
                        let _ = self
                            .audit
                            .record(
                                "device",
                                "client_key_pinned",
                                &format!("pubkey_fp={}", crate::keys::fingerprint(pk)),
                            )
                            .await;
                    }
                    None => {
                        let _ = self
                            .audit
                            .record("device", "client_key_cleared", "pin removed")
                            .await;
                    }
                }
                *self.client_pin.write().await = pubkey;
            }
            Msg::PairingCompleted => {
                self.rotate_pairing_code(out).await;
            }
            Msg::Signed { payload, sig } => {
                let pin = self.client_pin.read().await.clone();
                let Some(pin) = pin else {
                    // Signed frame but nothing pinned to verify
                    // against (should not happen: the relay only
                    // pins via pairing, then tells us).
                    self.refuse_sig(out, None, "signed", "refused: bad signature")
                        .await;
                    return;
                };
                if !crate::keys::verify_hex(&pin, payload.as_bytes(), &sig) {
                    let (id, ty) = parse_payload_meta(&payload);
                    self.refuse_sig(out, id, ty, "refused: bad signature").await;
                    return;
                }
                match serde_json::from_str::<Msg>(&payload) {
                    Ok(inner) if !matches!(inner, Msg::Signed { .. }) => {
                        self.handle_inner(inner, out).await;
                    }
                    _ => {
                        self.refuse_sig(out, None, "signed", "refused: bad signature")
                            .await;
                    }
                }
            }
            msg => {
                if is_request_msg(&msg) {
                    if self.client_pin.read().await.is_some() {
                        let id = request_id_of(&msg).map(|s| s.to_string());
                        self.refuse_sig(out, id, msg_type(&msg), "refused: unsigned request")
                            .await;
                        return;
                    }
                }
                self.handle_inner(msg, out).await;
            }
        }
    }

    /// Audit + Error-frame a signing refusal. The audit detail
    /// carries the reason and the inner frame type when parseable,
    /// never the signature (Slice E, E6).
    async fn refuse_sig(
        &self,
        out: &mpsc::UnboundedSender<String>,
        id: Option<String>,
        inner_type: &str,
        reason: &str,
    ) {
        let _ = self
            .audit
            .record(
                "device",
                "sig_refused",
                &format!("{reason} type={inner_type}"),
            )
            .await;
        (self.events)(DeviceEvent::Refused {
            id: id.clone(),
            reason: reason.to_string(),
        });
        // B4: the refusal carries a machine-readable class so the
        // client can tell "your key no longer matches the pin"
        // apart from a device that is simply offline (in the
        // 2026-11-27 re-pair incident the two were
        // indistinguishable from the client side).
        let code = if reason.contains("unsigned") {
            "unsigned_request"
        } else {
            "bad_signature"
        };
        send(
            out,
            &Msg::Error {
                id,
                message: reason.to_string(),
                code: Some(code.to_string()),
            },
        );
    }

    async fn handle_inner(self: &Arc<Self>, msg: Msg, out: &mpsc::UnboundedSender<String>) {
        match msg {
            Msg::Ping => send(out, &Msg::Pong),
            Msg::SetPaused { paused } => {
                self.set_paused(paused, "client").await;
            }
            Msg::StateGet { id } => {
                send(
                    out,
                    &Msg::State {
                        id,
                        paused: self.state.is_paused(),
                        device_name: self.cfg.device_name.clone(),
                        os: std::env::consts::OS.to_string(),
                        recent_events: crate::health::recent(&self.cfg.data_dir, 10),
                    },
                );
            }
            Msg::ApprovalDecision {
                approval_id,
                decision,
            } => {
                self.decide_approval(&approval_id, decision).await;
            }
            // Gated requests run in spawned tasks so an Ask wait
            // never blocks this read loop.
            Msg::Exec {
                id,
                cmd,
                cwd,
                timeout_s,
            } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.exec_task(id, cmd, cwd, timeout_s, out).await;
                });
            }
            Msg::FileRead { id, path } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.file_read_task(id, path, out).await;
                });
            }
            Msg::FileWrite { id, path, content } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.file_write_task(id, path, content, out).await;
                });
            }
            Msg::FileList { id, path } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.file_list_task(id, path, out).await;
                });
            }
            Msg::ProcStart {
                id,
                cmd,
                cwd,
                timeout_s,
            } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.proc_start_task(id, cmd, cwd, timeout_s, out).await;
                });
            }
            Msg::ProcList { id } => {
                let entries = self.procs.list().await;
                send(out, &Msg::ProcEntries { id, entries });
            }
            Msg::ProcKill { id, proc_id } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.proc_kill_task(id, proc_id, out).await;
                });
            }
            Msg::ProcTail { id, proc_id, lines } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.proc_tail_task(id, proc_id, lines, out).await;
                });
            }
            Msg::ProcWrite { id, proc_id, data } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.proc_write_task(id, proc_id, data, out).await;
                });
            }
            Msg::McpList { id } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.mcp_list_task(id, out).await;
                });
            }
            Msg::McpCall {
                id,
                server,
                tool,
                args,
            } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.mcp_call_task(id, server, tool, args, out).await;
                });
            }
            Msg::UiaSnapshot { id, max_nodes, window } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.uia_task(id, max_nodes, window, out).await;
                });
            }
            Msg::WindowList { id } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.window_list_task(id, out).await;
                });
            }
            Msg::WindowRaise { id, selector } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.window_raise_task(id, selector, out).await;
                });
            }
            Msg::Screenshot { id, max_width } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.screenshot_task(id, max_width, out).await;
                });
            }
            Msg::UiaAction {
                id,
                snapshot_id,
                node,
                action,
                value,
            } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.uia_action_task(id, snapshot_id, node, action, value, out)
                        .await;
                });
            }
            Msg::Input {
                id,
                kind,
                x,
                y,
                text,
                keys,
                delta,
            } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.input_task(id, kind, x, y, text, keys, delta, out).await;
                });
            }
            Msg::InputBatch { id, steps } => {
                let dev = self.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    dev.input_batch_task(id, steps, out).await;
                });
            }
            Msg::ApiSubscribe { id } => {
                self.api_subscribe(&id).await;
            }
            Msg::ApiChunk { id, text } => {
                self.api_deliver(&id, ApiEvent::Chunk(text)).await;
            }
            Msg::ApiEscalate { id } => {
                self.api_deliver(&id, ApiEvent::Escalate).await;
            }
            Msg::ApiResult { id, text } => {
                self.api_deliver(&id, ApiEvent::Done(text)).await;
            }
            _ => {}
        }
    }

    async fn exec_task(
        self: Arc<Self>,
        id: String,
        cmd: String,
        cwd: Option<String>,
        timeout_s: u64,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self.gate_approval(Capability::Exec, &id, &cmd, &out).await {
            self.refuse(&out, &id, reason).await;
            return;
        }
        let _ = self.audit.record("client", "exec_start", &cmd).await;
        (self.events)(DeviceEvent::ExecStarted {
            id: id.clone(),
            cmd: cmd.clone(),
        });
        let mut rx = crate::exec::exec_stream(cmd, cwd, timeout_s);
        let mut done = (None, false);
        while let Some(ev) = rx.recv().await {
            match ev {
                ExecEvent::Output { stream, data } => {
                    (self.events)(DeviceEvent::ExecOutput {
                        id: id.clone(),
                        stream: stream.clone(),
                        data: data.clone(),
                    });
                    send(
                        &out,
                        &Msg::ExecOutput {
                            id: id.clone(),
                            stream,
                            data,
                        },
                    );
                }
                ExecEvent::Done {
                    exit_code,
                    timed_out,
                } => {
                    done = (exit_code, timed_out);
                }
            }
        }
        let _ = self
            .audit
            .record(
                "device",
                "exec_done",
                &format!("exit={:?} timed_out={}", done.0, done.1),
            )
            .await;
        (self.events)(DeviceEvent::ExecDone {
            id: id.clone(),
            exit_code: done.0,
            timed_out: done.1,
        });
        send(
            &out,
            &Msg::ExecDone {
                id,
                exit_code: done.0,
                timed_out: done.1,
            },
        );
    }

    async fn file_read_task(
        self: Arc<Self>,
        id: String,
        path: String,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::FileRead, &id, &path, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match files::read_file(&path).await {
            Ok(content) => {
                let _ = self.audit.record("client", "file_read", &path).await;
                (self.events)(DeviceEvent::FileOp {
                    action: "file_read".into(),
                    detail: path.clone(),
                });
                send(&out, &Msg::FileData { id, path, content });
            }
            Err(e) => send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: e.to_string(),
                    code: None,
                },
            ),
        }
    }

    async fn file_write_task(
        self: Arc<Self>,
        id: String,
        path: String,
        content: String,
        out: mpsc::UnboundedSender<String>,
    ) {
        // Detail is the path only: file contents never enter the
        // approval surface or the audit log (A10, no secrets).
        if let Err(reason) = self
            .gate_approval(Capability::FileWrite, &id, &path, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match files::write_file(&self.cfg.data_dir, &path, &content).await {
            Ok(shadow) => {
                let detail = format!("{path} shadow={shadow:?}");
                let _ = self.audit.record("client", "file_write", &detail).await;
                (self.events)(DeviceEvent::FileOp {
                    action: "file_write".into(),
                    detail,
                });
                send(&out, &Msg::FileWritten { id, path, shadow });
            }
            Err(e) => send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: e.to_string(),
                    code: None,
                },
            ),
        }
    }

    async fn file_list_task(
        self: Arc<Self>,
        id: String,
        path: String,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::FileRead, &id, &path, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match files::list_dir(&path).await {
            Ok(entries) => send(&out, &Msg::FileEntries { id, path, entries }),
            Err(e) => send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: e.to_string(),
                    code: None,
                },
            ),
        }
    }

    async fn proc_start_task(
        self: Arc<Self>,
        id: String,
        cmd: String,
        cwd: Option<String>,
        timeout_s: u64,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self.gate_approval(Capability::Exec, &id, &cmd, &out).await {
            self.refuse(&out, &id, reason).await;
            return;
        }
        let _ = self.audit.record("client", "proc_start", &cmd).await;
        match self
            .procs
            .start(id.clone(), cmd, cwd, timeout_s, out.clone())
            .await
        {
            Ok(proc_id) => send(&out, &Msg::ProcStarted { id, proc_id }),
            Err(e) => send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: e,
                    code: None,
                },
            ),
        }
    }

    async fn proc_kill_task(
        self: Arc<Self>,
        id: String,
        proc_id: String,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::Exec, &id, &proc_id, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        let ok = self.procs.kill(&proc_id).await;
        let _ = self
            .audit
            .record("client", "proc_kill", &format!("{proc_id} ok={ok}"))
            .await;
        send(&out, &Msg::ProcKilled { id, proc_id, ok });
    }

    async fn proc_tail_task(
        self: Arc<Self>,
        id: String,
        proc_id: String,
        lines: u32,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::Exec, &id, &proc_id, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match self.procs.tail(&proc_id, lines).await {
            Some(info) => {
                let _ = self
                    .audit
                    .record("client", "proc_tail", &format!("{proc_id} ok=true"))
                    .await;
                send(
                    &out,
                    &Msg::ProcTailResult {
                        id,
                        proc_id,
                        found: true,
                        status: info.status,
                        exit_code: info.exit_code,
                        started_at: Some(info.started_at),
                        last_output_at: info.last_output_at,
                        lines: info.lines,
                    },
                );
            }
            None => {
                let _ = self
                    .audit
                    .record("client", "proc_tail", &format!("{proc_id} ok=false"))
                    .await;
                send(
                    &out,
                    &Msg::ProcTailResult {
                        id,
                        proc_id,
                        found: false,
                        status: "exited".into(),
                        exit_code: None,
                        started_at: None,
                        last_output_at: None,
                        lines: Vec::new(),
                    },
                );
            }
        }
    }

    async fn proc_write_task(
        self: Arc<Self>,
        id: String,
        proc_id: String,
        data: String,
        out: mpsc::UnboundedSender<String>,
    ) {
        // Gate detail is the proc_id only: the written data never
        // enters the approval surface or the audit log; the audit
        // record below carries the byte count only
        // (SPEC_LONG_JOBS.md rail).
        if let Err(reason) = self
            .gate_approval(Capability::Exec, &id, &proc_id, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match self.procs.write(&proc_id, &data).await {
            Ok(n) => {
                let _ = self
                    .audit
                    .record("client", "proc_write", &format!("{proc_id} bytes={n}"))
                    .await;
                send(
                    &out,
                    &Msg::ProcWritten {
                        id,
                        proc_id,
                        ok: true,
                        bytes: n,
                    },
                );
            }
            Err(e) => send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: e,
                    code: None,
                },
            ),
        }
    }

    async fn mcp_list_task(self: Arc<Self>, id: String, out: mpsc::UnboundedSender<String>) {
        if let Err(reason) = self
            .gate_approval(Capability::Exec, &id, "mcp_list", &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        let cfgs = self.mcp.servers();
        let mut servers = Vec::new();
        let mut tools = Vec::new();
        for cfg in &cfgs {
            servers.push(cfg.name.clone());
            match self.mcp.list_tools(&cfg.name).await {
                Ok(names) => {
                    for n in names {
                        tools.push(format!("{}:{}", cfg.name, n));
                    }
                }
                Err(e) => tools.push(format!("{}:<error: {}>", cfg.name, e)),
            }
        }
        send(&out, &Msg::McpServers { id, servers, tools });
    }

    async fn mcp_call_task(
        self: Arc<Self>,
        id: String,
        server: String,
        tool: String,
        args: serde_json::Value,
        out: mpsc::UnboundedSender<String>,
    ) {
        let detail = format!("mcp_call {server}:{tool}");
        if let Err(reason) = self
            .gate_approval(Capability::Exec, &id, &detail, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        if self.mcp.servers().is_empty() {
            send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: "no mcp servers configured".into(),
                    code: None,
                },
            );
            return;
        }
        match self.mcp.call_tool(&server, &tool, args).await {
            Ok(result) => {
                let _ = self.audit.record("client", "mcp_call", &detail).await;
                send(&out, &Msg::McpResult { id, result });
            }
            Err(e) => send(
                &out,
                &Msg::Error {
                    id: Some(id),
                    message: e.to_string(),
                    code: None,
                },
            ),
        }
    }

    async fn window_list_task(
        self: Arc<Self>,
        id: String,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::Gui, &id, "window_list", &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match crate::gui::window_list().await {
            Ok(windows) => {
                let _ = self
                    .audit
                    .record("client", "window_list", &format!("count={}", windows.len()))
                    .await;
                send(&out, &Msg::WindowListResult { id, windows });
            }
            Err(e) => {
                let _ = self
                    .audit
                    .record("device", "gui_error", &format!("kind=window_list msg={e}"))
                    .await;
                send(&out, &Msg::Error { id: Some(id), message: e, code: None });
            }
        }
    }

    async fn window_raise_task(
        self: Arc<Self>,
        id: String,
        selector: crate::protocol::WindowSelector,
        out: mpsc::UnboundedSender<String>,
    ) {
        // Detail needs title/process: resolve via window_list when
        // possible (on non-Windows this errors, so detail falls
        // back to selector descriptors only).
        // Approval detail is descriptors only, built from the
        // selector (ask-ordering: no window listing before the
        // gate). After approval, the raise result supplies the
        // full title/process for the audit record below.
        let detail = if let Some(h) = selector.handle {
            format!("window_raise handle {h}")
        } else if let Some(p) = &selector.process {
            format!("window_raise \"\" ({p})")
        } else if let Some(t) = &selector.title_contains {
            format!("window_raise \"{t}\" ()")
        } else {
            "window_raise".to_string()
        };
        if let Err(reason) = self
            .gate_approval(Capability::Gui, &id, &detail, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match crate::gui::window_raise(selector).await {
            Ok(info) => {
                let audit_detail = format!("window_raise \"{}\" ({})", info.title, info.process);
                let _ = self.audit.record("client", "window_raise", &audit_detail).await;
                send(
                    &out,
                    &Msg::WindowRaised {
                        id,
                        handle: info.handle,
                        title: info.title,
                        process: info.process,
                    },
                );
            }
            Err(e) => {
                let _ = self
                    .audit
                    .record("device", "gui_error", &format!("kind=window_raise msg={e}"))
                    .await;
                send(&out, &Msg::Error { id: Some(id), message: e, code: None });
            }
        }
    }

    async fn uia_task(
        self: Arc<Self>,
        id: String,
        max_nodes: Option<u32>,
        window: Option<crate::protocol::WindowSelector>,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::Gui, &id, "uia_snapshot", &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match crate::gui::uia_snapshot(max_nodes, window).await {
            Ok(outcome) => {
                // Audit records counts only, never tree content
                // (SPEC_PHASE3_GUI.md, criterion P4).
                let _ = self
                    .audit
                    .record(
                        "client",
                        "uia_snapshot",
                        &format!(
                            "nodes={} truncated={}",
                            outcome.node_count, outcome.truncated
                        ),
                    )
                    .await;
                send(
                    &out,
                    &Msg::UiaTree {
                        id,
                        json: outcome.json,
                        node_count: outcome.node_count,
                        truncated: outcome.truncated,
                        snapshot_id: outcome.snapshot_id,
                    },
                );
            }
            Err(e) => {
                let _ = self
                    .audit
                    .record("device", "gui_error", &format!("kind=uia_snapshot msg={e}"))
                    .await;
                send(
                    &out,
                    &Msg::Error {
                        id: Some(id),
                        message: e,
                        code: None,
                    },
                );
            }
        }
    }

    async fn uia_action_task(
        self: Arc<Self>,
        id: String,
        snapshot_id: String,
        node: u32,
        action: String,
        value: Option<String>,
        out: mpsc::UnboundedSender<String>,
    ) {
        // Approval detail names the target element when the
        // snapshot is still cached; set_value shows only the
        // value's char count, never the value (A10, no secrets).
        let mut detail = match crate::gui::snapshot_descriptor(&snapshot_id, node) {
            Some((name, control_type)) => {
                format!("uia_action {action} on {control_type} \"{name}\"")
            }
            None => format!("uia_action {action} on snapshot {snapshot_id} node {node}"),
        };
        if action == "set_value" {
            let n = value.as_deref().map(|v| v.chars().count()).unwrap_or(0);
            detail.push_str(&format!(" ({n} chars)"));
        }
        if let Err(reason) = self
            .gate_approval(Capability::Gui, &id, &detail, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match crate::gui::uia_action(&snapshot_id, node, &action, value).await {
            Ok(()) => {
                let _ = self.audit.record("client", "uia_action", &detail).await;
                send(&out, &Msg::UiaActionDone { id, action });
            }
            Err(e) => {
                let _ = self
                    .audit
                    .record("device", "gui_error", &format!("kind=uia_action msg={e}"))
                    .await;
                send(
                    &out,
                    &Msg::Error {
                        id: Some(id),
                        message: e,
                        code: None,
                    },
                );
            }
        }
    }

    async fn input_task(
        self: Arc<Self>,
        id: String,
        kind: String,
        x: Option<i32>,
        y: Option<i32>,
        text: Option<String>,
        keys: Option<String>,
        delta: Option<i32>,
        out: mpsc::UnboundedSender<String>,
    ) {
        // Approval detail by kind; `type` shows the char count
        // only, never the text itself (A10, no secrets).
        let detail = match kind.as_str() {
            "click" | "double_click" | "right_click" => format!(
                "input {kind} at ({}, {})",
                x.unwrap_or_default(),
                y.unwrap_or_default()
            ),
            "type" => format!(
                "input type {} chars",
                text.as_deref().map(|s| s.chars().count()).unwrap_or(0)
            ),
            "key" => format!("input key {}", keys.as_deref().unwrap_or_default()),
            "scroll" => format!(
                "input scroll at ({}, {}) delta {}",
                x.unwrap_or_default(),
                y.unwrap_or_default(),
                delta.unwrap_or_default()
            ),
            _ => format!("input {kind}"),
        };
        if let Err(reason) = self
            .gate_approval(Capability::Gui, &id, &detail, &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        let req = crate::gui::InputRequest {
            kind: kind.clone(),
            x,
            y,
            text,
            keys,
            delta,
        };
        match crate::gui::send_input(req).await {
            Ok(()) => {
                let _ = self.audit.record("client", "input", &detail).await;
                send(&out, &Msg::InputDone { id, kind });
            }
            Err(e) => {
                let _ = self
                    .audit
                    .record("device", "gui_error", &format!("kind=input msg={e}"))
                    .await;
                send(
                    &out,
                    &Msg::Error {
                        id: Some(id),
                        message: e,
                        code: None,
                    },
                );
            }
        }
    }

    async fn input_batch_task(
        self: Arc<Self>,
        id: String,
        steps: Vec<crate::protocol::BatchStep>,
        out: mpsc::UnboundedSender<String>,
    ) {
        let mut noop = |_: usize, _: &crate::protocol::StepResult| {};
        match self.batch_core(&id, &steps, &out, &mut noop).await {
            Ok(outcome) => {
                send(
                    &out,
                    &Msg::InputBatchDone {
                        id,
                        results: outcome.results,
                        failed_index: outcome.failed_index,
                        error: outcome.error,
                    },
                );
            }
            Err(reason) => {
                self.refuse(&out, &id, reason).await;
            }
        }
    }

    /// The shared batch path (relay input_batch and the local
    /// API endpoint): validate the whole batch, take ONE gate for
    /// it, then execute locally and sequentially with no per-step
    /// gating, stopping at the first failing step. Err(reason)
    /// means refused BEFORE any step executed (validation or
    /// gate); the caller renders the refusal in its own protocol.
    /// `on_step` fires after each executed step.
    async fn batch_core(
        &self,
        id: &str,
        steps: &[crate::protocol::BatchStep],
        out: &mpsc::UnboundedSender<String>,
        on_step: &mut (dyn FnMut(usize, &crate::protocol::StepResult) + Send),
    ) -> Result<BatchOutcome, String> {
        use crate::protocol::BatchStep;
        // Pre-validate the whole batch: an approval never covers
        // a batch the device would refuse to run (step cap, wait
        // cap, per-step shapes). Refused before any approval.
        crate::gui::validate_batch(steps)?;
        // ONE approval for the whole batch; the detail is the
        // digest (type steps are char counts, never text).
        let digest = crate::gui::batch_digest(steps, &|sid, n| {
            crate::gui::snapshot_descriptor(sid, n)
        });
        let detail = format!("batch ({} steps): {}", steps.len(), digest);
        self.gate_approval(Capability::Gui, id, &detail, out)
            .await?;
        // Execute locally, sequentially, no per-step round trip
        // or gating. Stop at the first failing step.
        let mut results: Vec<crate::protocol::StepResult> = Vec::new();
        let mut failed_index: Option<usize> = None;
        let mut error: Option<String> = None;
        for (i, step) in steps.iter().enumerate() {
            let r: Result<(), String> = match step {
                BatchStep::Wait { ms } => {
                    tokio::time::sleep(std::time::Duration::from_millis(*ms)).await;
                    Ok(())
                }
                BatchStep::UiaAction {
                    snapshot_id,
                    node,
                    action,
                    value,
                } => {
                    crate::gui::uia_action(snapshot_id, *node, action, value.clone()).await
                }
                _ => match crate::gui::batch_step_input_request(step) {
                    Some(req) => crate::gui::send_input(req).await,
                    None => Err("unhandled batch step".into()),
                },
            };
            let sr = match r {
                Ok(()) => crate::protocol::StepResult {
                    ok: true,
                    error: None,
                },
                Err(e) => {
                    failed_index = Some(i);
                    error = Some(e.clone());
                    crate::protocol::StepResult {
                        ok: false,
                        error: Some(e),
                    }
                }
            };
            let failed = !sr.ok;
            on_step(i, &sr);
            results.push(sr);
            if failed {
                break;
            }
        }
        let done = results.iter().filter(|r| r.ok).count();
        let _ = self
            .audit
            .record(
                "client",
                "input_batch",
                &format!("{detail} | done={done} failed_index={failed_index:?}"),
            )
            .await;
        Ok(BatchOutcome {
            results,
            failed_index,
            error,
        })
    }

    /// Run a batch for the local API endpoint (SPEC_API.md):
    /// identical validation, gating, and execution to the relay
    /// input_batch path (batch_core); per-step results stream to
    /// `on_step` as they land. When the device is connected, the
    /// session's out channel carries any approval frames; when
    /// offline a sink channel stands in and approvals resolve
    /// through local surfaces only (the console event fires
    /// either way).
    pub async fn api_run_batch(
        &self,
        id: &str,
        steps: Vec<crate::protocol::BatchStep>,
        on_step: &mut (dyn FnMut(usize, &crate::protocol::StepResult) + Send),
    ) -> Result<BatchOutcome, String> {
        match self.out_sender.lock().await.clone() {
            Some(out) => self.batch_core(id, &steps, &out, on_step).await,
            None => {
                let (sink, _rx) = mpsc::unbounded_channel::<String>();
                self.batch_core(id, &steps, &sink, on_step).await
            }
        }
    }

    async fn screenshot_task(
        self: Arc<Self>,
        id: String,
        max_width: Option<u32>,
        out: mpsc::UnboundedSender<String>,
    ) {
        if let Err(reason) = self
            .gate_approval(Capability::Gui, &id, "screenshot", &out)
            .await
        {
            self.refuse(&out, &id, reason).await;
            return;
        }
        match crate::gui::screenshot(max_width).await {
            Ok(outcome) => {
                // Audit records dimensions + byte size only, never
                // image data (SPEC_PHASE3_GUI.md, criterion P4).
                let _ = self
                    .audit
                    .record(
                        "client",
                        "screenshot",
                        &format!(
                            "width={} height={} bytes={}",
                            outcome.width,
                            outcome.height,
                            outcome.png.len()
                        ),
                    )
                    .await;
                send(
                    &out,
                    &Msg::ScreenshotData {
                        id,
                        png_b64: crate::gui::base64_encode(&outcome.png),
                        width: outcome.width,
                        height: outcome.height,
                    },
                );
            }
            Err(e) => {
                let _ = self
                    .audit
                    .record("device", "gui_error", &format!("kind=screenshot msg={e}"))
                    .await;
                send(
                    &out,
                    &Msg::Error {
                        id: Some(id),
                        message: e,
                        code: None,
                    },
                );
            }
        }
    }
}

/// Outcome of waiting for the next relay frame under a deadline.
enum FrameOutcome {
    /// An application text frame to dispatch.
    Text(String),
    /// A non-text frame (Pong, Ping, Binary): no dispatch, but it
    /// proves the path is alive and resets the deadline.
    Liveness,
    /// The peer closed the session (Close frame or stream end).
    Closed,
    /// Nothing arrived within the deadline: half-open connection.
    Dead,
    /// The stream itself errored.
    StreamError(tokio_tungstenite::tungstenite::Error),
}

/// Wait for one frame with a hard deadline. Extracted from
/// serve_once so the deadline logic is unit-testable with fake
/// streams (see the tests module).
async fn next_frame<S>(stream: &mut S, deadline: std::time::Duration) -> FrameOutcome
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    match tokio::time::timeout(deadline, stream.next()).await {
        Err(_) => FrameOutcome::Dead,
        Ok(None) => FrameOutcome::Closed,
        Ok(Some(Ok(Message::Text(text)))) => FrameOutcome::Text(text.to_string()),
        Ok(Some(Ok(Message::Close(_)))) => FrameOutcome::Closed,
        Ok(Some(Ok(_))) => FrameOutcome::Liveness,
        Ok(Some(Err(e))) => FrameOutcome::StreamError(e),
    }
}

fn send(out: &mpsc::UnboundedSender<String>, msg: &Msg) {
    if let Ok(text) = serde_json::to_string(msg) {
        let _ = out.send(text);
    }
}

/// Client -> device request frames: the frames the Slice E signing
/// gate protects. Device -> client frames, Ping, and relay control
/// frames are not requests.
fn is_request_msg(msg: &Msg) -> bool {
    matches!(
        msg,
        Msg::Exec { .. }
            | Msg::FileRead { .. }
            | Msg::FileWrite { .. }
            | Msg::FileList { .. }
            | Msg::StateGet { .. }
            | Msg::SetPaused { .. }
            | Msg::ApprovalDecision { .. }
            | Msg::ProcStart { .. }
            | Msg::ProcList { .. }
            | Msg::ProcKill { .. }
            | Msg::ProcTail { .. }
            | Msg::ProcWrite { .. }
            | Msg::McpList { .. }
            | Msg::McpCall { .. }
            | Msg::UiaSnapshot { .. }
            | Msg::Screenshot { .. }
            | Msg::UiaAction { .. }
            | Msg::Input { .. }
            | Msg::InputBatch { .. }
            | Msg::WindowList { .. }
            | Msg::WindowRaise { .. }
            | Msg::ApiSubscribe { .. }
            | Msg::ApiChunk { .. }
            | Msg::ApiEscalate { .. }
            | Msg::ApiResult { .. }
    )
}

fn request_id_of(msg: &Msg) -> Option<&str> {
    match msg {
        Msg::Exec { id, .. }
        | Msg::FileRead { id, .. }
        | Msg::FileWrite { id, .. }
        | Msg::FileList { id, .. }
        | Msg::StateGet { id }
        | Msg::ProcStart { id, .. }
        | Msg::ProcList { id }
        | Msg::ProcKill { id, .. }
        | Msg::ProcTail { id, .. }
        | Msg::ProcWrite { id, .. }
        | Msg::McpList { id }
        | Msg::McpCall { id, .. }
        | Msg::UiaSnapshot { id, .. }
        | Msg::Screenshot { id, .. }
        | Msg::UiaAction { id, .. }
        | Msg::Input { id, .. }
        | Msg::WindowList { id }
        | Msg::WindowRaise { id, .. }
        | Msg::ApiSubscribe { id }
        | Msg::ApiChunk { id, .. }
        | Msg::ApiEscalate { id }
        | Msg::ApiResult { id, .. }
        | Msg::InputBatch { id, .. } => Some(id),
        _ => None,
    }
}

fn msg_type(msg: &Msg) -> &'static str {
    match msg {
        Msg::Hello { .. } => "hello",
        Msg::Welcome { .. } => "welcome",
        Msg::Error { .. } => "error",
        Msg::Ping => "ping",
        Msg::Pong => "pong",
        Msg::Exec { .. } => "exec",
        Msg::ExecOutput { .. } => "exec_output",
        Msg::ExecDone { .. } => "exec_done",
        Msg::FileRead { .. } => "file_read",
        Msg::FileData { .. } => "file_data",
        Msg::FileWrite { .. } => "file_write",
        Msg::FileWritten { .. } => "file_written",
        Msg::FileList { .. } => "file_list",
        Msg::FileEntries { .. } => "file_entries",
        Msg::StateGet { .. } => "state_get",
        Msg::State { .. } => "state",
        Msg::SetPaused { .. } => "set_paused",
        Msg::ApprovalRequest { .. } => "approval_request",
        Msg::ApprovalDecision { .. } => "approval_decision",
        Msg::ApprovalResolved { .. } => "approval_resolved",
        Msg::ProcStart { .. } => "proc_start",
        Msg::ProcStarted { .. } => "proc_started",
        Msg::ProcOutput { .. } => "proc_output",
        Msg::ProcDone { .. } => "proc_done",
        Msg::ProcList { .. } => "proc_list",
        Msg::ProcEntries { .. } => "proc_entries",
        Msg::ProcKill { .. } => "proc_kill",
        Msg::ProcKilled { .. } => "proc_killed",
        Msg::ProcTail { .. } => "proc_tail",
        Msg::ProcTailResult { .. } => "proc_tail_result",
        Msg::ProcWrite { .. } => "proc_write",
        Msg::ProcWritten { .. } => "proc_written",
        Msg::McpList { .. } => "mcp_list",
        Msg::McpServers { .. } => "mcp_servers",
        Msg::McpCall { .. } => "mcp_call",
        Msg::McpResult { .. } => "mcp_result",
        Msg::UiaSnapshot { .. } => "uia_snapshot",
        Msg::UiaTree { .. } => "uia_tree",
        Msg::Screenshot { .. } => "screenshot",
        Msg::ScreenshotData { .. } => "screenshot_data",
        Msg::UiaAction { .. } => "uia_action",
        Msg::UiaActionDone { .. } => "uia_action_done",
        Msg::Input { .. } => "input",
        Msg::InputDone { .. } => "input_done",
        Msg::InputBatch { .. } => "input_batch",
        Msg::InputBatchDone { .. } => "input_batch_done",
        Msg::WindowList { .. } => "window_list",
        Msg::WindowListResult { .. } => "window_list_result",
        Msg::WindowRaise { .. } => "window_raise",
        Msg::WindowRaised { .. } => "window_raised",
        Msg::Signed { .. } => "signed",
        Msg::ClientKey { .. } => "client_key",
        Msg::PairingCompleted => "pairing_completed",
        Msg::PairingCode { .. } => "pairing_code",
        Msg::ApiSubscribe { .. } => "api_subscribe",
        Msg::ApiTask { .. } => "api_task",
        Msg::ApiChunk { .. } => "api_chunk",
        Msg::ApiEscalate { .. } => "api_escalate",
        Msg::ApiResult { .. } => "api_result",
    }
}

/// Best-effort (id, type) extraction from a signed payload whose
/// signature failed: used only to address the refusal Error frame
/// and to label the audit record.
fn parse_payload_meta(payload: &str) -> (Option<String>, &'static str) {
    match serde_json::from_str::<Msg>(payload) {
        Ok(m) => (request_id_of(&m).map(|s| s.to_string()), msg_type(&m)),
        Err(_) => (None, "unparseable"),
    }
}

#[cfg(test)]
mod tests {
    use super::{next_frame, relay_connect_url, FrameOutcome};
    use futures_util::StreamExt;
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn liveness_constants_relationship() {
        // The deadline must tolerate at least two full ping cycles
        // (a lost pong or a scheduling stall must not flap the
        // link), and both must sit in the ranges the incident fix
        // calls for (ping 20-30 s, deadline 60-90 s).
        assert!((20..=30).contains(&super::DEFAULT_PING_INTERVAL_S));
        assert!((60..=90).contains(&super::DEFAULT_READ_DEADLINE_S));
        assert!(
            super::DEFAULT_READ_DEADLINE_S >= 2 * super::DEFAULT_PING_INTERVAL_S,
            "deadline must cover >= 2 ping intervals"
        );
    }

    #[tokio::test]
    async fn deadline_fires_on_silent_peer() {
        // The incident shape: a peer that never sends anything.
        // The old loop awaited this forever; the deadline must
        // declare the connection Dead in bounded time.
        let mut stream = futures_util::stream::pending::<
            Result<Message, tokio_tungstenite::tungstenite::Error>,
        >();
        let out = next_frame(&mut stream, Duration::from_millis(50)).await;
        assert!(matches!(out, FrameOutcome::Dead));
    }

    #[tokio::test]
    async fn pong_counts_as_liveness_then_silence_kills() {
        // A Pong resets the wait (Liveness, not dispatch); the
        // silence after it still trips the deadline.
        let mut stream = futures_util::stream::iter(vec![Ok::<
            Message,
            tokio_tungstenite::tungstenite::Error,
        >(Message::Pong(Vec::new().into()))])
        .chain(futures_util::stream::pending());
        let out = next_frame(&mut stream, Duration::from_millis(500)).await;
        assert!(matches!(out, FrameOutcome::Liveness));
        let out = next_frame(&mut stream, Duration::from_millis(50)).await;
        assert!(matches!(out, FrameOutcome::Dead));
    }

    #[tokio::test]
    async fn close_frame_ends_session_promptly() {
        let mut stream = futures_util::stream::iter(vec![Ok::<
            Message,
            tokio_tungstenite::tungstenite::Error,
        >(Message::Close(None))]);
        let out = next_frame(&mut stream, Duration::from_secs(60)).await;
        assert!(matches!(out, FrameOutcome::Closed));
    }

    #[tokio::test]
    async fn text_frame_is_dispatched() {
        let mut stream = futures_util::stream::iter(vec![Ok::<
            Message,
            tokio_tungstenite::tungstenite::Error,
        >(Message::Text("hello".into()))]);
        let out = next_frame(&mut stream, Duration::from_secs(60)).await;
        match out {
            FrameOutcome::Text(t) => assert_eq!(t, "hello"),
            _ => panic!("expected Text outcome"),
        }
    }

    #[test]
    fn relay_connect_url_examples() {
        assert_eq!(
            relay_connect_url("ws://127.0.0.1:8793", "dev-link"),
            "ws://127.0.0.1:8793/?link=dev-link"
        );
        assert_eq!(
            relay_connect_url("ws://127.0.0.1:8793/", "dev-link"),
            "ws://127.0.0.1:8793/?link=dev-link"
        );
        assert_eq!(
            relay_connect_url("wss://relay.example.workers.dev", "link-ab12"),
            "wss://relay.example.workers.dev/?link=link-ab12"
        );
        assert_eq!(
            relay_connect_url("ws://h:1/base", "x"),
            "ws://h:1/base?link=x"
        );
        assert_eq!(
            relay_connect_url("ws://h:1?foo=bar", "x"),
            "ws://h:1/?foo=bar&link=x"
        );
    }
}
