//! `muse-link api-listen`: the persistent agent-side subscriber
//! for local-API tasks (SPEC_API.md). The agent IS the API
//! backend: this command holds the client connection, sends
//! ApiSubscribe (refreshed every 30 s against the device's 90 s
//! lease), and answers ApiTask frames from stdin.
//!
//! Stdout protocol (one line per event, flushed):
//!   task {"id":"..","depth":"fast","prompt":".."}
//!       an ApiTask arrived (JSON, single line)
//!   current <id>
//!       the named task is now the one stdin lines apply to
//!       (printed when a task becomes current)
//! Status and warnings go to stderr.
//!
//! Stdin grammar (applies to the current task; tasks queue in
//! arrival order when several are outstanding):
//!   <any other line>   one ApiChunk with the line as its text
//!   .                  ApiResult: the current task is done
//!   /escalate          ApiEscalate: continue the current task
//!                      as a full turn under the same id
//! Runs until stdin EOF (exit 0) or the relay connection drops
//! (exit 1).

use futures_util::stream::SplitStream;
use futures_util::StreamExt;
use link_core::protocol::Msg;
use std::collections::VecDeque;
use std::io::Write;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type ClientStream = SplitStream<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>>;

struct Task {
    id: String,
    depth: String,
    prompt: String,
}

fn print_task(task: &Task) {
    let line = serde_json::json!({
        "id": task.id,
        "depth": task.depth,
        "prompt": task.prompt,
    });
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "task {line}");
    let _ = out.flush();
}

fn print_current(id: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "current {id}");
    let _ = out.flush();
}

/// Spawn a thread forwarding stdin lines into a channel; the
/// channel closes at EOF, which is the command's exit signal.
fn spawn_stdin_lines() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        let mut lock = stdin.lock();
        let mut buf = String::new();
        loop {
            buf.clear();
            match lock.read_line(&mut buf) {
                Ok(0) => break, // EOF
                Ok(_) => {
                    let line = buf
                        .trim_end_matches('\n')
                        .trim_end_matches('\r')
                        .to_string();
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    rx
}

pub async fn run(send: &dyn Fn(&Msg), mut stream: ClientStream, pending: Vec<Msg>) -> i32 {
    let subscribe = |send: &dyn Fn(&Msg)| {
        send(&Msg::ApiSubscribe {
            id: link_core::new_id("apisub"),
        });
    };
    subscribe(send);
    eprintln!("api-listen: subscribed as agent; stdin lines answer the current task");

    let mut stdin_rx = spawn_stdin_lines();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await; // consume the immediate first tick

    let mut queue: VecDeque<Task> = VecDeque::new();
    let mut current: Option<Task> = None;

    // Tasks stashed before the Welcome (rare, but lose nothing).
    for m in pending {
        if let Msg::ApiTask { id, prompt, depth } = m {
            let t = Task { id, depth, prompt };
            print_task(&t);
            queue.push_back(t);
        }
    }

    loop {
        // Promote the next queued task when idle.
        if current.is_none() {
            if let Some(t) = queue.pop_front() {
                print_current(&t.id);
                current = Some(t);
            }
        }
        tokio::select! {
            frame = stream.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(Msg::ApiTask { id, prompt, depth }) =
                            serde_json::from_str::<Msg>(&text)
                        {
                            let t = Task { id, depth, prompt };
                            print_task(&t);
                            queue.push_back(t);
                        }
                        // Every other frame (relay broadcasts for
                        // other commands, approvals, pings) is not
                        // this command's business.
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        eprintln!("api-listen: relay closed the connection");
                        return 1;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        eprintln!("api-listen: relay error: {e}");
                        return 1;
                    }
                }
            }
            line = stdin_rx.recv() => {
                let Some(line) = line else {
                    // stdin EOF: the operator is done.
                    return 0;
                };
                let Some(task) = &current else {
                    eprintln!("api-listen: no current task; line ignored");
                    continue;
                };
                if line == "." {
                    send(&Msg::ApiResult {
                        id: task.id.clone(),
                        text: None,
                    });
                    current = None;
                } else if line == "/escalate" {
                    send(&Msg::ApiEscalate { id: task.id.clone() });
                } else {
                    send(&Msg::ApiChunk {
                        id: task.id.clone(),
                        text: line,
                    });
                }
            }
            _ = heartbeat.tick() => {
                subscribe(send);
            }
        }
    }
}
