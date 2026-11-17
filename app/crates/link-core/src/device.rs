//! The device runtime: owns the relay connection, gates every
//! request on the kill switch and the user's tiers, executes, and
//! audits on-device. Used by the headless agent (dev harness) and
//! by the Tauri app (product), which differ only in how they render
//! DeviceEvents.

use crate::audit::AuditLog;
use crate::exec::ExecEvent;
use crate::protocol::Msg;
use crate::tiers::{Capability, Tiers};
use crate::{files, LinkState};
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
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
}

pub type EventSink = Arc<dyn Fn(DeviceEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct DeviceConfig {
    pub relay_url: String,
    pub link_id: String,
    pub token: String,
    pub device_name: String,
    pub data_dir: PathBuf,
}

pub struct Device {
    cfg: DeviceConfig,
    state: LinkState,
    tiers: RwLock<Tiers>,
    audit: Arc<AuditLog>,
    events: EventSink,
}

impl Device {
    pub fn new(cfg: DeviceConfig, events: EventSink) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        let tiers = std::fs::read_to_string(cfg.data_dir.join("tiers.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Ok(Arc::new(Self {
            audit: Arc::new(AuditLog::new(&cfg.data_dir)),
            cfg,
            state: LinkState::new(),
            tiers: RwLock::new(tiers),
            events,
        }))
    }

    pub fn device_name(&self) -> &str {
        &self.cfg.device_name
    }
    pub fn is_paused(&self) -> bool {
        self.state.is_paused()
    }

    pub async fn set_paused(self: &Arc<Self>, paused: bool, actor: &str) {
        self.state.set_paused(paused);
        let _ = self
            .audit
            .record(actor, "set_paused", &paused.to_string())
            .await;
        (self.events)(DeviceEvent::PausedChanged { paused });
    }

    async fn gate(&self, cap: Capability) -> Result<(), String> {
        if self.state.is_paused() {
            return Err("refused: link is paused on this PC (kill switch)".into());
        }
        self.tiers.read().await.check(cap)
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
            },
        );
    }

    /// Connect and serve, reconnecting with backoff until stopped.
    pub async fn run(self: Arc<Self>) {
        let _ = self
            .audit
            .record("device", "agent_start", &self.cfg.device_name)
            .await;
        loop {
            match self.serve_once().await {
                Ok(()) => (self.events)(DeviceEvent::Disconnected),
                Err(e) => {
                    let _ = self
                        .audit
                        .record("device", "link_error", &e.to_string())
                        .await;
                    (self.events)(DeviceEvent::Disconnected);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    async fn serve_once(self: &Arc<Self>) -> Result<()> {
        let (ws, _) = tokio_tungstenite::connect_async(&self.cfg.relay_url).await?;
        let (mut sink, mut stream) = ws.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if sink.send(Message::Text(text.into())).await.is_err() {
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
            },
        );
        let _ = self
            .audit
            .record("device", "link_connected", &self.cfg.relay_url)
            .await;
        (self.events)(DeviceEvent::Connected);
        while let Some(Ok(msg)) = stream.next().await {
            if let Message::Text(text) = msg {
                if let Ok(parsed) = serde_json::from_str::<Msg>(&text) {
                    self.handle(parsed, &out_tx).await;
                }
            }
        }
        writer.abort();
        Ok(())
    }

    async fn handle(self: &Arc<Self>, msg: Msg, out: &mpsc::UnboundedSender<String>) {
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
                    },
                );
            }
            Msg::Exec { id, cmd, cwd, timeout_s } => {
                if let Err(reason) = self.gate(Capability::Exec).await {
                    self.refuse(out, &id, reason).await;
                    return;
                }
                let _ = self.audit.record("client", "exec_start", &cmd).await;
                (self.events)(DeviceEvent::ExecStarted { id: id.clone(), cmd: cmd.clone() });
                let out2 = out.clone();
                let audit = self.audit.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    let mut rx = crate::exec::exec_stream(cmd, cwd, timeout_s);
                    let mut done = (None, false);
                    while let Some(ev) = rx.recv().await {
                        match ev {
                            ExecEvent::Output { stream, data } => {
                                (events)(DeviceEvent::ExecOutput {
                                    id: id.clone(),
                                    stream: stream.clone(),
                                    data: data.clone(),
                                });
                                send(
                                    &out2,
                                    &Msg::ExecOutput { id: id.clone(), stream, data },
                                );
                            }
                            ExecEvent::Done { exit_code, timed_out } => {
                                done = (exit_code, timed_out);
                            }
                        }
                    }
                    let _ = audit
                        .record(
                            "device",
                            "exec_done",
                            &format!("exit={:?} timed_out={}", done.0, done.1),
                        )
                        .await;
                    (events)(DeviceEvent::ExecDone {
                        id: id.clone(),
                        exit_code: done.0,
                        timed_out: done.1,
                    });
                    send(
                        &out2,
                        &Msg::ExecDone { id, exit_code: done.0, timed_out: done.1 },
                    );
                });
            }
            Msg::FileRead { id, path } => {
                if let Err(reason) = self.gate(Capability::FileRead).await {
                    self.refuse(out, &id, reason).await;
                    return;
                }
                match files::read_file(&path).await {
                    Ok(content) => {
                        let _ = self.audit.record("client", "file_read", &path).await;
                        (self.events)(DeviceEvent::FileOp {
                            action: "file_read".into(),
                            detail: path.clone(),
                        });
                        send(out, &Msg::FileData { id, path, content });
                    }
                    Err(e) => {
                        send(out, &Msg::Error { id: Some(id), message: e.to_string() })
                    }
                }
            }
            Msg::FileWrite { id, path, content } => {
                if let Err(reason) = self.gate(Capability::FileWrite).await {
                    self.refuse(out, &id, reason).await;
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
                        send(out, &Msg::FileWritten { id, path, shadow });
                    }
                    Err(e) => {
                        send(out, &Msg::Error { id: Some(id), message: e.to_string() })
                    }
                }
            }
            Msg::FileList { id, path } => {
                if let Err(reason) = self.gate(Capability::FileRead).await {
                    self.refuse(out, &id, reason).await;
                    return;
                }
                match files::list_dir(&path).await {
                    Ok(entries) => send(out, &Msg::FileEntries { id, path, entries }),
                    Err(e) => {
                        send(out, &Msg::Error { id: Some(id), message: e.to_string() })
                    }
                }
            }
            _ => {}
        }
    }
}

fn send(out: &mpsc::UnboundedSender<String>, msg: &Msg) {
    if let Ok(text) = serde_json::to_string(msg) {
        let _ = out.send(text);
    }
}
