//! Dev relay: routes JSON frames between one device and any number
//! of clients per link_id. Store-and-forward: requests sent while
//! the device is offline queue (bounded, in-memory only) and flush
//! on reconnect (M3 refinement, replaces the dropped git degraded
//! mode). Production relay is the Cloudflare Worker + Durable
//! Object with the same wire protocol (DECISION_MATRICES M3).
//!
//! Slice F persistence: the link trust state (device pubkey pin,
//! paired flag, pinned client key, pending pairing-completed flag)
//! is written to a JSON state file at $RELAY_STATE (default
//! ./relay-state.json) on every mutation and loaded at startup.
//! The file holds pubkeys and flags only — never pairing codes or
//! secret keys. The request queue stays in-memory by design.

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::Message;

const QUEUE_CAP: usize = 100;

#[derive(Default)]
struct Room {
    device: Option<mpsc::UnboundedSender<String>>,
    clients: HashMap<u64, mpsc::UnboundedSender<String>>,
    queue: VecDeque<String>,
    /// TOFU: first device pubkey seen for this link (DESIGN s6).
    device_pubkey: Option<String>,
    /// Pairing code announced by the device (its current code; the
    /// device is the source of truth and rotates it after each
    /// completed pairing). Burned (cleared) when a pairing
    /// completes; re-adopted from the device's next announcement.
    /// Never persisted.
    expected_pairing_code: Option<String>,
    /// A client has completed pairing for this link.
    paired: bool,
    /// TOFU at pairing: the paired client's Ed25519 pubkey, pinned
    /// when pairing completes (Slice E). A re-pairing presenting
    /// the device's current rotated code replaces it.
    client_pubkey: Option<String>,
    /// A pairing completed while the device was offline (or its
    /// rotation notice is otherwise undelivered): the device is
    /// told PairingCompleted on its next hello so it rotates.
    pairing_completed_pending: bool,
}

/// The persisted slice of a Room (Slice F). Pubkeys + flags only.
#[derive(Serialize, Deserialize, Clone, Default)]
struct PersistRoom {
    #[serde(default)]
    device_pubkey: Option<String>,
    #[serde(default)]
    paired: bool,
    #[serde(default)]
    client_pubkey: Option<String>,
    #[serde(default)]
    pairing_completed_pending: bool,
}

struct State {
    rooms: HashMap<String, Room>,
    state_path: PathBuf,
}

impl State {
    fn load(state_path: PathBuf) -> Self {
        let mut rooms: HashMap<String, Room> = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&state_path) {
            if let Ok(persisted) = serde_json::from_str::<HashMap<String, PersistRoom>>(&text) {
                for (link_id, pr) in persisted {
                    rooms.insert(
                        link_id,
                        Room {
                            device_pubkey: pr.device_pubkey,
                            paired: pr.paired,
                            client_pubkey: pr.client_pubkey,
                            pairing_completed_pending: pr.pairing_completed_pending,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        Self { rooms, state_path }
    }

    /// Snapshot the persist fields of every room to the state
    /// file (tmp + rename). Called on every trust-state mutation.
    fn save(&self) {
        let persisted: HashMap<String, PersistRoom> = self
            .rooms
            .iter()
            .filter(|(_, r)| {
                r.device_pubkey.is_some()
                    || r.paired
                    || r.client_pubkey.is_some()
                    || r.pairing_completed_pending
            })
            .map(|(id, r)| {
                (
                    id.clone(),
                    PersistRoom {
                        device_pubkey: r.device_pubkey.clone(),
                        paired: r.paired,
                        client_pubkey: r.client_pubkey.clone(),
                        pairing_completed_pending: r.pairing_completed_pending,
                    },
                )
            })
            .collect();
        if let Ok(text) = serde_json::to_string(&persisted) {
            let tmp = self.state_path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.state_path);
            }
        }
    }
}

fn is_request(v: &Value) -> bool {
    matches!(
        v.get("type").and_then(|t| t.as_str()),
        Some("exec")
            | Some("file_read")
            | Some("file_write")
            | Some("file_list")
            | Some("state_get")
            | Some("set_paused")
            | Some("approval_decision")
            | Some("proc_start")
            | Some("proc_list")
            | Some("proc_kill")
            | Some("proc_tail")
            | Some("proc_write")
            | Some("mcp_list")
            | Some("mcp_call")
            | Some("uia_snapshot")
            | Some("screenshot")
            | Some("uia_action")
            | Some("input")
            | Some("input_batch")
            | Some("window_list")
            | Some("window_raise")
            | Some("signed")
    )
}

/// Frames only the relay or the device may originate. A client
/// sending one is spoofing the trust channel (e.g. a forged
/// client_key could clear the device's pin): drop, never forward.
fn is_relay_only_frame(v: &Value) -> bool {
    matches!(
        v.get("type").and_then(|t| t.as_str()),
        Some("client_key") | Some("pairing_completed") | Some("pairing_code")
    )
}

fn client_key_frame(pubkey: &Option<String>) -> String {
    serde_json::json!({"type": "client_key", "pubkey": pubkey}).to_string()
}

fn pairing_completed_frame() -> String {
    serde_json::json!({"type": "pairing_completed"}).to_string()
}

#[tokio::main]
async fn main() -> Result<()> {
    let addr = std::env::var("RELAY_ADDR").unwrap_or_else(|_| "127.0.0.1:8787".into());
    // Fail closed: the relay refuses to start without an explicitly
    // configured token; there is no default credential.
    let token = std::env::var("RELAY_TOKEN").map_err(|_| {
        anyhow::anyhow!("relay token not configured: set the RELAY_TOKEN environment variable")
    })?;
    let state_path = PathBuf::from(
        std::env::var("RELAY_STATE").unwrap_or_else(|_| "relay-state.json".into()),
    );
    let listener = TcpListener::bind(&addr).await?;
    let state = Arc::new(Mutex::new(State::load(state_path)));
    {
        let st = state.lock().await;
        println!(
            "relay listening on {addr} ({} persisted link(s))",
            st.rooms.len()
        );
    }
    let mut conn_seq: u64 = 0;
    loop {
        let (stream, _) = listener.accept().await?;
        conn_seq += 1;
        let state = state.clone();
        let token = token.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_conn(stream, state, token, conn_seq).await {
                eprintln!("conn {conn_seq} ended: {e}");
            }
        });
    }
}

async fn handle_conn(
    stream: tokio::net::TcpStream,
    state: Arc<Mutex<State>>,
    token: String,
    conn_id: u64,
) -> Result<()> {
    let ws = tokio_tungstenite::accept_async(stream).await?;
    let (mut sink, mut stream) = ws.split();
    let first = match stream.next().await {
        Some(Ok(Message::Text(t))) => t,
        _ => anyhow::bail!("no hello frame"),
    };
    let hello: Value = serde_json::from_str(&first)?;
    if hello.get("token").and_then(|t| t.as_str()) != Some(token.as_str()) {
        anyhow::bail!("bad token");
    }
    let role = hello
        .get("role")
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .to_string();
    let link_id = hello
        .get("link_id")
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .to_string();
    if link_id.is_empty() || (role != "device" && role != "client") {
        anyhow::bail!("bad hello");
    }
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });
    // Register, compute welcome, flush queue to a fresh device.
    // Device pubkey TOFU + pairing checks (DESIGN s6) and the
    // Slice E client-key pin run here, before the welcome frame.
    let hello_pubkey = hello
        .get("pubkey")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string());
    let hello_pairing = hello
        .get("pairing_code")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string());
    let hello_client_pubkey = hello
        .get("client_pubkey")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string());
    let mut queued: Vec<String> = Vec::new();
    // Frames for a freshly connected device, sent after its
    // welcome and BEFORE the queued requests: the device must hold
    // the client pin before it can verify queued signed frames.
    let mut device_pre: Vec<String> = Vec::new();
    let device_online;
    {
        let mut st = state.lock().await;
        let mut dirty = false;
        let room = st.rooms.entry(link_id.clone()).or_default();
        if role == "device" {
            if let Some(pk) = &hello_pubkey {
                match &room.device_pubkey {
                    None => {
                        room.device_pubkey = Some(pk.clone());
                        dirty = true;
                    }
                    Some(stored) if stored != pk => {
                        writer.abort();
                        anyhow::bail!("device pubkey mismatch");
                    }
                    _ => {}
                }
            }
            // The device is the source of truth for its current
            // pairing code (it rotates after each pairing).
            if let Some(code) = &hello_pairing {
                room.expected_pairing_code = Some(code.clone());
            }
            room.device = Some(out_tx.clone());
            device_online = true;
            if room.client_pubkey.is_some() || room.paired {
                device_pre.push(client_key_frame(&room.client_pubkey));
            }
            if room.pairing_completed_pending {
                device_pre.push(pairing_completed_frame());
                room.pairing_completed_pending = false;
                dirty = true;
            }
            queued = room.queue.drain(..).collect();
        } else {
            let mut just_paired = false;
            if !room.paired {
                if let Some(expected) = room.expected_pairing_code.clone() {
                    if hello_pairing.as_deref() == Some(expected.as_str()) {
                        room.paired = true;
                        room.expected_pairing_code = None; // burned
                        just_paired = true;
                    } else {
                        writer.abort();
                        anyhow::bail!("pairing required or wrong code");
                    }
                } else {
                    // Queueing is for paired links only: an unpaired
                    // link whose device has never announced a code can
                    // never authorize queued requests (the device
                    // would refuse them as bad signature, having no
                    // client pin). Reject like a wrong code.
                    writer.abort();
                    anyhow::bail!(
                        "pairing required or wrong code: device has not announced a code yet"
                    );
                }
            } else if let (Some(expected), Some(presented)) =
                (room.expected_pairing_code.clone(), hello_pairing.clone())
            {
                if presented == expected {
                    // Re-pairing with the device's current (rotated)
                    // code: replaces the client pin below.
                    room.expected_pairing_code = None; // burned
                    just_paired = true;
                }
                // A non-matching code from an already-paired link's
                // client is ignored (normal post-pair connection).
            }
            if just_paired {
                room.client_pubkey = hello_client_pubkey.clone();
                room.pairing_completed_pending = true;
                dirty = true;
                if let Some(dev) = &room.device {
                    let _ = dev.send(pairing_completed_frame());
                    let _ = dev.send(client_key_frame(&room.client_pubkey));
                    room.pairing_completed_pending = false;
                }
            }
            room.clients.insert(conn_id, out_tx.clone());
            device_online = room.device.is_some();
        }
        if dirty {
            st.save();
        }
    }
    let welcome = serde_json::json!({
        "type": "welcome",
        "link_id": link_id,
        "device_online": device_online,
    });
    let _ = out_tx.send(welcome.to_string());
    for f in device_pre {
        let _ = out_tx.send(f);
    }
    for q in queued {
        let _ = out_tx.send(q);
    }
    // Forward loop.
    while let Some(Ok(msg)) = stream.next().await {
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => break,
            _ => continue,
        };
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let mut st = state.lock().await;
        let room = st.rooms.entry(link_id.clone()).or_default();
        if role == "device" {
            // PairingCode is device -> relay only: adopt the new
            // expected code, never forward it to clients.
            if v.get("type").and_then(|t| t.as_str()) == Some("pairing_code") {
                if let Some(code) = v.get("code").and_then(|c| c.as_str()) {
                    room.expected_pairing_code = Some(code.to_string());
                }
                continue;
            }
            let targets: Vec<_> = room.clients.values().cloned().collect();
            drop(st);
            for t in targets {
                let _ = t.send(text.clone());
            }
        } else if is_relay_only_frame(&v) {
            // Spoofed trust-channel frame from a client: drop.
            continue;
        } else if let Some(dev) = &room.device {
            let _ = dev.send(text);
        } else if is_request(&v) {
            if room.queue.len() >= QUEUE_CAP {
                room.queue.pop_front();
            }
            room.queue.push_back(text);
        }
    }
    // Deregister.
    {
        let mut st = state.lock().await;
        if let Some(room) = st.rooms.get_mut(&link_id) {
            if role == "device" {
                room.device = None;
            } else {
                room.clients.remove(&conn_id);
            }
        }
    }
    writer.abort();
    Ok(())
}
