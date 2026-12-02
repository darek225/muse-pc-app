//! Process execution with streamed output. One task owns the child;
//! two reader tasks forward stdout/stderr as events; exit (or a
//! timeout kill) closes the stream with a Done event.

use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

fn spawn_reader<R>(
    pipe: R,
    name: &'static str,
    tx: mpsc::Sender<ExecEvent>,
) -> tokio::task::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx
                .send(ExecEvent::Output {
                    stream: name.to_string(),
                    data: line + "\n",
                })
                .await
                .is_err()
            {
                break;
            }
        }
    })
}

#[derive(Debug, Clone)]
pub enum ExecEvent {
    Output { stream: String, data: String },
    Done { exit_code: Option<i32>, timed_out: bool },
}

pub fn exec_stream(
    cmd: String,
    cwd: Option<String>,
    timeout_s: u64,
) -> mpsc::Receiver<ExecEvent> {
    let (tx, rx) = mpsc::channel::<ExecEvent>(256);
    tokio::spawn(async move {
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
            .kill_on_drop(true);
        crate::spawn::no_window(&mut builder);
        if let Some(dir) = &cwd {
            builder.current_dir(dir);
        }
        let mut child = match builder.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx
                    .send(ExecEvent::Output {
                        stream: "stderr".into(),
                        data: format!("spawn failed: {e}"),
                    })
                    .await;
                let _ = tx
                    .send(ExecEvent::Done {
                        exit_code: None,
                        timed_out: false,
                    })
                    .await;
                return;
            }
        };
        let mut readers = Vec::new();
        if let Some(pipe) = child.stdout.take() {
            readers.push(spawn_reader(pipe, "stdout", tx.clone()));
        }
        if let Some(pipe) = child.stderr.take() {
            readers.push(spawn_reader(pipe, "stderr", tx.clone()));
        }
        let (exit_code, timed_out) =
            match tokio::time::timeout(std::time::Duration::from_secs(timeout_s), child.wait())
                .await
            {
                Ok(Ok(status)) => (status.code(), false),
                Ok(Err(_)) => (None, false),
                Err(_) => {
                    let _ = child.kill().await;
                    (None, true)
                }
            };
        for r in readers {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), r).await;
        }
        let _ = tx.send(ExecEvent::Done { exit_code, timed_out }).await;
    });
    rx
}
