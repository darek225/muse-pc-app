//! muse-link: the agent-side client for the Muse PC link.
//! Usage:
//!   muse-link exec <cmd...>        run on the device, stream output
//!   muse-link read <path>          print a device file
//!   muse-link write <path> <file>  write a local file to the device
//!   muse-link list <path>          list a device directory
//!   muse-link state                device + link state
//!   muse-link pause | resume       kill switch
//! Config via env: MUSE_RELAY_URL, MUSE_LINK_ID, MUSE_LINK_TOKEN.

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use link_core::protocol::Msg;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.into())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        anyhow::bail!("usage: muse-link <exec|read|write|list|state|pause|resume> ...");
    }
    let relay_url = env_or("MUSE_RELAY_URL", "ws://127.0.0.1:8787");
    let link_id = env_or("MUSE_LINK_ID", "dev-link");
    let token = env_or("MUSE_LINK_TOKEN", "dev-token");
    let (ws, _) = tokio_tungstenite::connect_async(&relay_url)
        .await
        .with_context(|| format!("connect relay {relay_url}"))?;
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });
    let send = |msg: &Msg| {
        let _ = out_tx.send(serde_json::to_string(msg).unwrap());
    };
    send(&Msg::Hello {
        role: "client".into(),
        link_id: link_id.clone(),
        token,
        device_name: None,
    });
    // Expect Welcome first.
    let mut welcomed = false;
    let mut pending: Vec<Msg> = Vec::new();
    let mut next = stream.next();
    // Simple receive helper via a small state machine in-line below.
    macro_rules! recv {
        () => {
            loop {
                if let Some(m) = pending.pop() {
                    break m;
                }
                match (&mut next).await {
                    Some(Ok(Message::Text(t))) => {
                        next = stream.next();
                        match serde_json::from_str::<Msg>(&t) {
                            Ok(m) => break m,
                            Err(_) => continue,
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        anyhow::bail!("relay closed the connection")
                    }
                    Some(Ok(_)) => {
                        next = stream.next();
                        continue;
                    }
                    Some(Err(e)) => anyhow::bail!("relay error: {e}"),
                }
            }
        };
    }
    while !welcomed {
        match recv!() {
            Msg::Welcome { device_online, .. } => {
                if !device_online {
                    eprintln!("note: device offline; request will queue at the relay");
                }
                welcomed = true;
            }
            m => pending.push(m),
        }
    }
    let cmd = args[0].as_str();
    let code: i32 = match cmd {
        "exec" => {
            if args.len() < 2 {
                anyhow::bail!("usage: muse-link exec <cmd...>");
            }
            let id = link_core::new_id("exec");
            send(&Msg::Exec {
                id: id.clone(),
                cmd: args[1..].join(" "),
                cwd: None,
                timeout_s: 300,
            });
            loop {
                match recv!() {
                    Msg::ExecOutput { id: i, stream, data } if i == id => {
                        if stream == "stderr" {
                            eprint!("{data}");
                        } else {
                            print!("{data}");
                        }
                    }
                    Msg::ExecDone { id: i, exit_code, timed_out } if i == id => {
                        if timed_out {
                            eprintln!("[timed out]");
                            break 124;
                        }
                        break exit_code.unwrap_or(1);
                    }
                    Msg::Error { id: i, message } if i.as_deref() == Some(&id) => {
                        eprintln!("error: {message}");
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "read" => {
            let id = link_core::new_id("read");
            send(&Msg::FileRead { id: id.clone(), path: args[1].clone() });
            loop {
                match recv!() {
                    Msg::FileData { id: i, content, .. } if i == id => {
                        print!("{content}");
                        break 0;
                    }
                    Msg::Error { id: i, message } if i.as_deref() == Some(&id) => {
                        eprintln!("error: {message}");
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "write" => {
            let content = std::fs::read_to_string(&args[2])
                .with_context(|| format!("read local file {}", args[2]))?;
            let id = link_core::new_id("write");
            send(&Msg::FileWrite { id: id.clone(), path: args[1].clone(), content });
            loop {
                match recv!() {
                    Msg::FileWritten { id: i, path, shadow } if i == id => {
                        println!("wrote {path} (shadow: {})", shadow.as_deref().unwrap_or("none"));
                        break 0;
                    }
                    Msg::Error { id: i, message } if i.as_deref() == Some(&id) => {
                        eprintln!("error: {message}");
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "list" => {
            let id = link_core::new_id("list");
            send(&Msg::FileList { id: id.clone(), path: args[1].clone() });
            loop {
                match recv!() {
                    Msg::FileEntries { id: i, entries, .. } if i == id => {
                        for e in entries {
                            println!("{e}");
                        }
                        break 0;
                    }
                    Msg::Error { id: i, message } if i.as_deref() == Some(&id) => {
                        eprintln!("error: {message}");
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "state" => {
            let id = link_core::new_id("state");
            send(&Msg::StateGet { id: id.clone() });
            loop {
                match recv!() {
                    Msg::State { id: i, paused, device_name, os } if i == id => {
                        println!("device={device_name} os={os} paused={paused}");
                        break 0;
                    }
                    Msg::Error { id: i, message } if i.as_deref() == Some(&id) => {
                        eprintln!("error: {message}");
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "pause" | "resume" => {
            send(&Msg::SetPaused { paused: cmd == "pause" });
            // Give the frame a moment to flush before closing.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            println!("link {}", if cmd == "pause" { "paused" } else { "resumed" });
            0
        }
        other => anyhow::bail!("unknown subcommand: {other}"),
    };
    writer.abort();
    std::process::exit(code);
}
