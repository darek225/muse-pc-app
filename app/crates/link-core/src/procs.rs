//! Long-lived tracked processes (Phase 3 proc management). Each
//! proc is spawned through the same shell selection as exec.rs,
//! registered in a table, and streamed to the requesting client.
//! A waiter task owns the child, forwards stdout/stderr, honours
//! kill requests and the (optional) timeout, then marks the entry
//! exited. Entries stay in the table after exit so proc_list can
//! report them until the device restarts.

use crate::protocol::Msg;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, Mutex};

struct ProcSlot {
    cmd: String,
    done: Mutex<(bool, Option<i32>)>,
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
}

#[derive(Default)]
pub struct ProcRegistry {
    slots: Mutex<HashMap<String, Arc<ProcSlot>>>,
}

fn send(out: &mpsc::UnboundedSender<String>, msg: &Msg) {
    if let Ok(text) = serde_json::to_string(msg) {
        let _ = out.send(text);
    }
}

fn spawn_pipe_reader<R>(
    pipe: R,
    stream_name: &'static str,
    out: mpsc::UnboundedSender<String>,
    id: String,
    proc_id: String,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            send(
                &out,
                &Msg::ProcOutput {
                    id: id.clone(),
                    proc_id: proc_id.clone(),
                    stream: stream_name.to_string(),
                    data: line + "\n",
                },
            );
        }
    });
}

impl ProcRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Spawn `cmd`, register it, stream output to `out` tagged with
    /// request `id`. Returns the new proc_id (or an error string).
    pub async fn start(
        self: &Arc<Self>,
        id: String,
        cmd: String,
        cwd: Option<String>,
        timeout_s: u64,
        out: mpsc::UnboundedSender<String>,
    ) -> Result<String, String> {
        let proc_id = crate::new_id("proc");
        let mut builder = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&cmd);
            c
        } else {
            let mut c = Command::new("sh");
            c.arg("-c").arg(&cmd);
            c
        };
        builder
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        if let Some(dir) = &cwd {
            builder.current_dir(dir);
        }
        let mut child = builder
            .spawn()
            .map_err(|e| format!("spawn failed: {e}"))?;
        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let slot = Arc::new(ProcSlot {
            cmd: cmd.clone(),
            done: Mutex::new((false, None)),
            kill_tx: Mutex::new(Some(kill_tx)),
        });
        self.slots
            .lock()
            .await
            .insert(proc_id.clone(), slot.clone());
        // Reader tasks forward output lines as ProcOutput frames.
        if let Some(pipe) = child.stdout.take() {
            spawn_pipe_reader(pipe, "stdout", out.clone(), id.clone(), proc_id.clone());
        }
        if let Some(pipe) = child.stderr.take() {
            spawn_pipe_reader(pipe, "stderr", out.clone(), id.clone(), proc_id.clone());
        }
        // Waiter: owns the child; exit, kill, or timeout ends it.
        // Handlers run after the select futures are dropped, so
        // they may borrow the child again to kill/wait it.
        let slot_w = slot.clone();
        let pid_w = proc_id.clone();
        tokio::spawn(async move {
            let mut kill_rx = kill_rx;
            let (exit_code, timed_out) = tokio::select! {
                r = child.wait() => (r.ok().and_then(|s| s.code()), false),
                _ = &mut kill_rx => {
                    let _ = child.kill().await;
                    (child.wait().await.ok().and_then(|s| s.code()), false)
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(timeout_s)), if timeout_s > 0 => {
                    let _ = child.kill().await;
                    (child.wait().await.ok().and_then(|s| s.code()), true)
                }
            };
            *slot_w.done.lock().await = (true, exit_code);
            *slot_w.kill_tx.lock().await = None;
            send(
                &out,
                &Msg::ProcDone {
                    id,
                    proc_id: pid_w,
                    exit_code,
                    timed_out,
                },
            );
        });
        Ok(proc_id)
    }

    pub async fn list(&self) -> Vec<String> {
        let slots = self.slots.lock().await;
        let mut out = Vec::new();
        for (pid, slot) in slots.iter() {
            let (done, code) = *slot.done.lock().await;
            let status = if done {
                format!("exited({})", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into()))
            } else {
                "running".to_string()
            };
            out.push(format!("{pid} {status} {}", slot.cmd));
        }
        out.sort();
        out
    }

    pub async fn kill(&self, proc_id: &str) -> bool {
        let slot = {
            let slots = self.slots.lock().await;
            slots.get(proc_id).cloned()
        };
        let Some(slot) = slot else { return false };
        if slot.done.lock().await.0 {
            return false;
        }
        let tx = slot.kill_tx.lock().await.take();
        if let Some(tx) = tx {
            let _ = tx.send(());
            true
        } else {
            false
        }
    }
}
