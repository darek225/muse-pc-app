//! Dev relay: routes JSON frames between one device and any number
//! of clients per link_id. Store-and-forward: requests sent while
//! the device is offline queue (bounded) and flush on reconnect
//! (M3 refinement, replaces the dropped git degraded mode).
//! Production relay is the Cloudflare Worker + Durable Object with
//! the same wire protocol (DECISION_MATRICES M3).

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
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
    /// Pairing code announced by the device, burned on first use.
    expected_pairing_code: Option<String>,
    /// In-memory only: a relay restart resets pairing.
    paired: bool,
}

#[derive(Default)]
struct State {
    rooms: HashMap<String, Room>,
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
            | Some("mcp_list")
            | Some("mcp_call")
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    let addr = std::env::var("RELAY_ADDR").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let token = std::env::var("RELAY_TOKEN").unwrap_or_else(|_| "dev-token".into());
    let listener = TcpListener::bind(&addr).await?;
    println!("relay listening on {addr}");
    let state = Arc::new(Mutex::new(State::default()));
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
    // Device pubkey TOFU + one-time pairing code checks (DESIGN s6)
    // run here, before the welcome frame is sent.
    let hello_pubkey = hello
        .get("pubkey")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string());
    let hello_pairing = hello
        .get("pairing_code")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string());
    let mut queued: Vec<String> = Vec::new();
    let device_online;
    {
        let mut st = state.lock().await;
        let room = st.rooms.entry(link_id.clone()).or_default();
        if role == "device" {
            if let Some(pk) = &hello_pubkey {
                match &room.device_pubkey {
                    None => room.device_pubkey = Some(pk.clone()),
                    Some(stored) if stored != pk => {
                        writer.abort();
                        anyhow::bail!("device pubkey mismatch");
                    }
                    _ => {}
                }
            }
            if !room.paired {
                if let Some(code) = &hello_pairing {
                    room.expected_pairing_code = Some(code.clone());
                }
            }
            room.device = Some(out_tx.clone());
            device_online = true;
            queued = room.queue.drain(..).collect();
        } else {
            if !room.paired {
                if let Some(expected) = room.expected_pairing_code.clone() {
                    if hello_pairing.as_deref() == Some(expected.as_str()) {
                        room.paired = true;
                        room.expected_pairing_code = None; // burned
                    } else {
                        writer.abort();
                        anyhow::bail!("pairing required or wrong code");
                    }
                }
                // expected None: device has not announced a code yet
                // (pre-device queueing) — accept for back-compat.
            }
            room.clients.insert(conn_id, out_tx.clone());
            device_online = room.device.is_some();
        }
    }
    let welcome = serde_json::json!({
        "type": "welcome",
        "link_id": link_id,
        "device_online": device_online,
    });
    let _ = out_tx.send(welcome.to_string());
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
            let targets: Vec<_> = room.clients.values().cloned().collect();
            drop(st);
            for t in targets {
                let _ = t.send(text.clone());
            }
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
