//! muse-link: the agent-side client for the Muse PC link.
//! Usage:
//!   muse-link exec <cmd...>        run on the device, stream output
//!   muse-link read <path>          print a device file
//!   muse-link write <path> <file>  write a local file to the device
//!                                  (<file> may be - for stdin)
//!   muse-link list <path>          list a device directory
//!   muse-link state                device + link state
//!   muse-link health               state + recent connection events
//!   muse-link pause | resume       kill switch
//!   muse-link approve [--always] <approval_id>
//!   muse-link deny <approval_id>
//!   muse-link proc-start <cmd...>  start a tracked long-lived proc
//!   muse-link proc-list            list tracked procs
//!   muse-link proc-kill <proc_id>  kill a tracked proc
//!   muse-link proc list|start|kill same as the flat proc-* commands
//!   muse-link proc tail <proc_id> [lines]
//!                                  print a proc's retained output tail
//!   muse-link proc write <proc_id> <text>
//!                                  write a line to a proc's stdin
//!   muse-link driver start -- <cmd...>
//!                                  start a resident driver proc and
//!                                  wait for its ready line
//!   muse-link driver call <proc_id> <request-json> [--timeout-ms N]
//!                                  one request/response round trip
//!                                  with the driver in <proc_id>;
//!                                  the JSON supplies op + fields but
//!                                  NOT id (the CLI assigns it)
//!   muse-link driver stop <proc_id>
//!                                  kill a driver proc
//!   muse-link mcp-list             list MCP servers + tools
//!   muse-link mcp-call <server> <tool> <json-args>
//!   muse-link uia [--max-nodes N]  print the device UIA tree (JSON)
//!   muse-link shot [out.png] [--max-width N]
//!                                  save a device screenshot PNG
//! Config via env: MUSE_RELAY_URL, MUSE_LINK_ID, MUSE_LINK_TOKEN,
//! MUSE_PAIRING_CODE (first client connection pairs with the device).
//! Slice E signing: an Ed25519 client keypair is loaded from
//! $MUSE_CLIENT_KEY (default ~/.muse-pc/client.key) or generated
//! there on first run; the secret is never printed. The pubkey
//! rides the Hello, the relay pins it at pairing, and every
//! request frame after the Hello is sent inside a signed envelope
//! the device verifies against that pin.

mod api_listen;

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use link_core::protocol::{Decision, Msg};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const USAGE: &str = "\
usage: muse-link <subcommand> ...
  exec <cmd...>            run on the device, stream output
  read <path>              print a device file
  write <path> <file>      write a local file to the device
                           (<file> may be - to read stdin)
  list <path>              list a device directory
  state                    device + link state
  health                   state + recent link connection events
  pause | resume           kill switch
  approve [--always] <id>  approve a pending request
  deny <id>                deny a pending request
  proc-start <cmd...>      start a tracked long-lived proc
  proc-list                list tracked procs
  proc-kill <proc_id>      kill a tracked proc
  proc list                same as proc-list (metadata incl.)
  proc start <cmd...>      same as proc-start
  proc kill <proc_id>      same as proc-kill
  proc tail <proc_id> [lines]
                           print retained tail + status metadata
  proc write <proc_id> <text>
                           write a line to the proc's stdin
  driver start -- <cmd...> start a resident driver proc (full
                           device command line after --) and wait
                           for its ready line (120s); prints
                           driver_ready proc_id=<id>
  driver call <proc_id> <request-json> [--timeout-ms N]
                           send one driver request and print ONLY
                           the response JSON; the request JSON
                           supplies op + fields but NOT id (the CLI
                           assigns and injects it). Exit: 0 ok,
                           3 driver answered ok:false, 4 timeout,
                           5 proc not found / exited before answering
  driver stop <proc_id>    kill a driver proc (proc-kill path)
  mcp-list                 list MCP servers + tools
  mcp-call <server> <tool> <json-args>
  uia [--max-nodes N] [--window <selector>]
                           print the device UIA tree (JSON)
  windows                  list device top-level windows
  window-raise <selector>  raise a window to foreground
                           <selector>: handle number | proc:<name> | title:<substr>
  uia-act <snapshot_id> <node> <action> [value]
                           act on a UIA snapshot element
  input click <x> <y>      raw mouse click at screen coords
  input double_click <x> <y>
  input right_click <x> <y>
  input type <text>        type unicode text (cap 4096 chars)
  input key <combo>        e.g. ctrl+l, win+r, f5
  input scroll <x> <y> <delta>
  input-batch <file.json>  run a batch of input/uia steps from a JSON file
  shot [out.png] [--max-width N]
                           save a device screenshot PNG
  api-listen               subscribe as the agent for local-API
                           tasks (SPEC_API.md): prints each task;
                           stdin lines are answer chunks for the
                           current task, a line with only . ends
                           it, /escalate escalates it to a full
                           turn; runs until stdin EOF";

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.into())
}

fn parse_selector(s: &str) -> link_core::protocol::WindowSelector {
    if let Some(rest) = s.strip_prefix("proc:") {
        link_core::protocol::WindowSelector { handle: None, process: Some(rest.to_string()), title_contains: None }
    } else if let Some(rest) = s.strip_prefix("title:") {
        link_core::protocol::WindowSelector { handle: None, process: None, title_contains: Some(rest.to_string()) }
    } else if let Ok(h) = s.parse::<i64>() {
        link_core::protocol::WindowSelector { handle: Some(h), process: None, title_contains: None }
    } else {
        // Bare non-numeric treated as title substring for convenience
        link_core::protocol::WindowSelector { handle: None, process: None, title_contains: Some(s.to_string()) }
    }
}

/// B4: render an Error frame. A coded refusal names its failure
/// class and the likely cause, so a rotated client key is
/// diagnosable from the client side instead of looking exactly
/// like a dead device.
fn print_error(message: &str, code: &Option<String>) {
    match code.as_deref() {
        Some(c @ ("bad_signature" | "unsigned_request")) => {
            eprintln!(
                "error: class={c} {message}: the device refused this client's signature; \
                 the pinned client key does not match this client's key (a re-pair rotates \
                 the pin). Re-pair this client or restore its previous key file."
            );
        }
        Some(c) => eprintln!("error: class={c} {message}"),
        None => eprintln!("error: {message}"),
    }
}

/// Fresh random-ish u64 request id for a driver call
/// (SPEC_DRIVER.md): wall-clock nanoseconds mixed with the pid
/// and a per-process counter, so concurrent CLI invocations and
/// back-to-back calls never reuse an id within a proc's retained
/// tail window.
fn fresh_driver_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let id = nanos ^ ((std::process::id() as u64) << 32) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    if id == 0 { 1 } else { id }
}

fn print_approval(approval_id: &str, capability: &str, detail: &str) {
    eprintln!("approval required: id={approval_id} capability={capability} detail={detail}");
    eprintln!("(decide with: muse-link approve {approval_id} | muse-link approve --always {approval_id} | muse-link deny {approval_id})");
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        anyhow::bail!("{USAGE}");
    }
    if matches!(args[0].as_str(), "--help" | "-h" | "help") {
        println!("{USAGE}");
        return Ok(());
    }
    // `proc` group: normalize to the flat proc-* commands so both
    // spellings share one handler (SPEC_LONG_JOBS.md CLI section).
    let args: Vec<String> = if args[0] == "proc" {
        if args.len() < 2 {
            anyhow::bail!("usage: muse-link proc list|start|kill|tail|write ...");
        }
        let flat = match args[1].as_str() {
            "list" => "proc-list",
            "start" => "proc-start",
            "kill" => "proc-kill",
            "tail" => "proc-tail",
            "write" => "proc-write",
            other => anyhow::bail!("unknown proc subcommand: {other}"),
        };
        let mut v = vec![flat.to_string()];
        v.extend(args[2..].iter().cloned());
        v
    } else if args[0] == "driver" {
        // `driver` group: same normalization as `proc`
        // (SPEC_DRIVER.md). Everything after the subcommand is
        // passed through untouched, including the `--` separator
        // of `driver start -- <cmd...>`.
        if args.len() < 2 {
            anyhow::bail!("usage: muse-link driver start|call|stop ...");
        }
        let flat = match args[1].as_str() {
            "start" => "driver-start",
            "call" => "driver-call",
            "stop" => "driver-stop",
            other => anyhow::bail!("unknown driver subcommand: {other}"),
        };
        let mut v = vec![flat.to_string()];
        v.extend(args[2..].iter().cloned());
        v
    } else {
        args
    };
    // Arity for the file commands is validated BEFORE connecting
    // (B3): read/write/list index their arguments directly in
    // their handlers, so a missing argument (the classic case:
    // `muse-link write <path>` with content piped to stdin)
    // panicked the CLI with an index-out-of-bounds backtrace.
    // A usage error exits non-zero and names the expected form.
    match args[0].as_str() {
        "read" if args.len() < 2 => anyhow::bail!("usage: muse-link read <path>"),
        "list" if args.len() < 2 => anyhow::bail!("usage: muse-link list <path>"),
        "write" if args.len() < 3 => anyhow::bail!(
            "usage: muse-link write <path> <file> (use - as <file> to read the content from stdin)"
        ),
        _ => {}
    }
    let relay_url = env_or("MUSE_RELAY_URL", link_core::device::DEFAULT_RELAY_URL);
    let link_id = env_or("MUSE_LINK_ID", link_core::device::DEFAULT_LINK_ID);
    let token = std::env::var("MUSE_LINK_TOKEN")
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "relay token not configured: set the MUSE_LINK_TOKEN environment variable"
            )
        })?;
    let pairing_code = std::env::var("MUSE_PAIRING_CODE").ok();
    // Client signing key (Slice E): load-or-create, never printed.
    let client_key = {
        let path = std::env::var("MUSE_CLIENT_KEY")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                std::path::PathBuf::from(home)
                    .join(".muse-pc")
                    .join("client.key")
            });
        link_core::keys::load_or_create_signing_key(&path)
    };
    let client_pubkey = client_key
        .as_ref()
        .map(|k| link_core::keys::pubkey_hex(k));
    link_core::ensure_crypto_provider();
    let connect_url = link_core::device::relay_connect_url(&relay_url, &link_id);
    let (ws, _) = tokio_tungstenite::connect_async(&connect_url)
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
    let send_raw = |msg: &Msg| {
        let _ = out_tx.send(serde_json::to_string(msg).unwrap());
    };
    // Every post-Hello frame is a request: wrap it in a signed
    // envelope when this client holds a key (Slice E). Without a
    // key (key file could not be created), send plain — the device
    // accepts plain frames only while no client key is pinned.
    let send = |msg: &Msg| {
        let payload = serde_json::to_string(msg).unwrap();
        let text = match &client_key {
            Some(key) => {
                let sig = link_core::keys::sign_hex(key, payload.as_bytes());
                serde_json::to_string(&Msg::Signed { payload, sig }).unwrap()
            }
            None => payload,
        };
        let _ = out_tx.send(text);
    };
    send_raw(&Msg::Hello {
        role: "client".into(),
        link_id: link_id.clone(),
        token,
        device_name: None,
        pubkey: None,
        pairing_code,
        client_pubkey,
    });
    // Expect Welcome first.
    let mut welcomed = false;
    let mut pending: Vec<Msg> = Vec::new();
    let mut next = stream.next();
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
                    eprintln!("note: class=device_offline device offline; request will queue at the relay");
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
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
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
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    Msg::Error { message, code, .. }
                    if matches!(code.as_deref(), Some("bad_signature" | "unsigned_request")) => {
                        print_error(&message, &code);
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
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::FileData { id: i, content, .. } if i == id => {
                        print!("{content}");
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    Msg::Error { message, code, .. }
                    if matches!(code.as_deref(), Some("bad_signature" | "unsigned_request")) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "write" => {
            // `-` as the file argument reads the content from
            // stdin (B3), so `generate | muse-link write <path> -`
            // works instead of panicking.
            let content = if args[2] == "-" {
                use std::io::Read as _;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("read stdin")?;
                buf
            } else {
                std::fs::read_to_string(&args[2])
                    .with_context(|| format!("read local file {}", args[2]))?
            };
            let id = link_core::new_id("write");
            send(&Msg::FileWrite { id: id.clone(), path: args[1].clone(), content });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::FileWritten { id: i, path, shadow } if i == id => {
                        println!("wrote {path} (shadow: {})", shadow.as_deref().unwrap_or("none"));
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    Msg::Error { message, code, .. }
                    if matches!(code.as_deref(), Some("bad_signature" | "unsigned_request")) => {
                        print_error(&message, &code);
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
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::FileEntries { id: i, entries, .. } if i == id => {
                        for e in entries {
                            println!("{e}");
                        }
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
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
                    Msg::State { id: i, paused, device_name, os, .. } if i == id => {
                        println!("device={device_name} os={os} paused={paused}");
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    Msg::Error { message, code, .. }
                    if matches!(code.as_deref(), Some("bad_signature" | "unsigned_request")) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "health" => {
            let id = link_core::new_id("health");
            send(&Msg::StateGet { id: id.clone() });
            loop {
                match recv!() {
                    Msg::State { id: i, paused, device_name, os, recent_events } if i == id => {
                        println!("device={device_name} os={os} paused={paused}");
                        println!("recent link events (device connection log):");
                        if recent_events.is_empty() {
                            println!("  (none recorded)");
                        }
                        for e in &recent_events {
                            println!("  {e}");
                        }
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    Msg::Error { message, code, .. }
                    if matches!(code.as_deref(), Some("bad_signature" | "unsigned_request")) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "pause" | "resume" => {
            send(&Msg::SetPaused { paused: cmd == "pause" });
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            println!("link {}", if cmd == "pause" { "paused" } else { "resumed" });
            0
        }
        "approve" | "deny" => {
            let always = args.iter().any(|a| a == "--always");
            let approval_id = args[1..]
                .iter()
                .find(|a| !a.starts_with("--"))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("usage: muse-link approve [--always] <approval_id> | muse-link deny <approval_id>"))?;
            let decision = if cmd == "deny" {
                Decision::Deny
            } else if always {
                Decision::ApproveAlways
            } else {
                Decision::ApproveOnce
            };
            send(&Msg::ApprovalDecision {
                approval_id: approval_id.clone(),
                decision,
            });
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            println!("decision sent: {} for {}", decision.as_str(), approval_id);
            0
        }
        "proc-start" => {
            if args.len() < 2 {
                anyhow::bail!("usage: muse-link proc-start <cmd...>");
            }
            let id = link_core::new_id("procstart");
            send(&Msg::ProcStart {
                id: id.clone(),
                cmd: args[1..].join(" "),
                cwd: None,
                timeout_s: 300,
            });
            // Streams until the proc exits. Ctrl-C detaches the
            // client; the proc keeps running on the device.
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcStarted { id: i, proc_id } if i == id => {
                        println!("proc_id={proc_id}");
                    }
                    Msg::ProcOutput { id: i, stream, data, .. } if i == id => {
                        if stream == "stderr" {
                            eprint!("{data}");
                        } else {
                            print!("{data}");
                        }
                    }
                    Msg::ProcDone { id: i, exit_code, timed_out, .. } if i == id => {
                        if timed_out {
                            eprintln!("[timed out]");
                            break 124;
                        }
                        break exit_code.unwrap_or(1);
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "proc-list" => {
            let id = link_core::new_id("proclist");
            send(&Msg::ProcList { id: id.clone() });
            loop {
                match recv!() {
                    Msg::ProcEntries { id: i, entries } if i == id => {
                        for e in entries {
                            let exit = e
                                .exit_code
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "none".into());
                            let last = e
                                .last_output_at
                                .map(|t| t.to_string())
                                .unwrap_or_else(|| "none".into());
                            println!(
                                "{} {} started_at={} last_output_at={} exit_code={} timed_out={} {}",
                                e.proc_id, e.status, e.started_at, last, exit, e.timed_out, e.cmd
                            );
                        }
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "proc-kill" => {
            if args.len() < 2 {
                anyhow::bail!("usage: muse-link proc-kill <proc_id>");
            }
            let id = link_core::new_id("prockill");
            send(&Msg::ProcKill { id: id.clone(), proc_id: args[1].clone() });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcKilled { id: i, proc_id, ok } if i == id => {
                        println!("proc_kill {proc_id} ok={ok}");
                        break if ok { 0 } else { 1 };
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "proc-tail" => {
            if args.len() < 2 {
                anyhow::bail!("usage: muse-link proc tail <proc_id> [lines]");
            }
            let lines: u32 = if args.len() >= 3 {
                args[2]
                    .parse()
                    .map_err(|_| anyhow::anyhow!("usage: muse-link proc tail <proc_id> [lines]"))?
            } else {
                200
            };
            let id = link_core::new_id("proctail");
            send(&Msg::ProcTail {
                id: id.clone(),
                proc_id: args[1].clone(),
                lines,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcTailResult { id: i, proc_id, found, status, exit_code, started_at, last_output_at, lines } if i == id => {
                        let fmt_opt = |v: Option<u64>| {
                            v.map(|t| t.to_string()).unwrap_or_else(|| "none".into())
                        };
                        let exit = exit_code
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "none".into());
                        println!(
                            "proc_tail {proc_id} found={found} status={status} exit_code={exit} started_at={} last_output_at={}",
                            fmt_opt(started_at),
                            fmt_opt(last_output_at)
                        );
                        for line in lines {
                            println!("{line}");
                        }
                        break if found { 0 } else { 1 };
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "proc-write" => {
            if args.len() < 3 {
                anyhow::bail!("usage: muse-link proc write <proc_id> <text>");
            }
            // A trailing newline makes the write a complete line,
            // which is what line-oriented procs (cat, shells,
            // REPLs) consume.
            let mut data = args[2..].join(" ");
            data.push('\n');
            let id = link_core::new_id("procwrite");
            send(&Msg::ProcWrite {
                id: id.clone(),
                proc_id: args[1].clone(),
                data,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcWritten { id: i, proc_id, ok, bytes } if i == id => {
                        println!("proc_write {proc_id} ok={ok} bytes={bytes}");
                        break if ok { 0 } else { 1 };
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "driver-start" => {
            // muse-link driver start -- <cmd...>: the caller
            // composes the full device command line (the VM-side
            // wrapper knows the PC paths). Started via the
            // proc_start path with timeout_s=0 (no timeout: a
            // resident driver must not be reaped at the proc-start
            // default of 300s), then the ready line is awaited on
            // the SAME connection by polling proc_tail.
            let rest: &[String] = if args.get(1).map(|s| s.as_str()) == Some("--") {
                &args[2..]
            } else {
                &args[1..]
            };
            if rest.is_empty() {
                anyhow::bail!("usage: muse-link driver start -- <cmd...>");
            }
            let id = link_core::new_id("driverstart");
            send(&Msg::ProcStart {
                id: id.clone(),
                cmd: rest.join(" "),
                cwd: None,
                timeout_s: 0,
            });
            let mut proc_id: Option<String> = None;
            let mut failed = false;
            while proc_id.is_none() && !failed {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcStarted { id: i, proc_id: p } if i == id => {
                        proc_id = Some(p);
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        failed = true;
                    }
                    _ => {}
                }
            }
            let Some(proc_id) = proc_id else {
                anyhow::bail!("driver start: proc_start was refused by the device");
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            let mut result = 1;
            loop {
                if std::time::Instant::now() >= deadline {
                    eprintln!("driver start: timed out after 120s waiting for the ready line of {proc_id}");
                    break;
                }
                let tid = link_core::new_id("drivertail");
                send(&Msg::ProcTail { id: tid.clone(), proc_id: proc_id.clone(), lines: 2000 });
                let mut tail: Option<(bool, String, Vec<String>)> = None;
                while tail.is_none() {
                    match recv!() {
                        Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == tid => {
                            print_approval(&approval_id, &capability, &detail);
                        }
                        Msg::ProcTailResult { id: i, found, status, lines, .. } if i == tid => {
                            tail = Some((found, status, lines));
                        }
                        Msg::Error { id: i, message, code } if i.as_deref() == Some(&tid) => {
                            print_error(&message, &code);
                            tail = Some((false, "error".to_string(), Vec::new()));
                        }
                        _ => {}
                    }
                }
                let (found, status, lines) = tail.unwrap();
                if !found {
                    eprintln!("driver start: proc {proc_id} not found on the device");
                    break;
                }
                if let Some(ready) = link_core::driver::find_response(&lines, 0) {
                    if ready.get("ready").and_then(|v| v.as_bool()) == Some(true) {
                        println!("driver_ready proc_id={proc_id}");
                        result = 0;
                        break;
                    }
                }
                if status == "exited" {
                    eprintln!("driver start: proc {proc_id} exited before printing its ready line");
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            result
        }
        "driver-call" => {
            // muse-link driver call <proc_id> <request-json>
            // [--timeout-ms N]: ONE connection; the CLI assigns
            // the request id, writes the encoded request via
            // proc_write, then polls proc_tail for the sentinel
            // response. Stdout carries ONLY the response JSON.
            if args.len() < 3 {
                anyhow::bail!("usage: muse-link driver call <proc_id> <request-json> [--timeout-ms N]");
            }
            let mut timeout_ms: u64 = 60000;
            let mut ti = 3;
            while ti < args.len() {
                if args[ti] == "--timeout-ms" && ti + 1 < args.len() {
                    timeout_ms = args[ti + 1]
                        .parse()
                        .map_err(|_| anyhow::anyhow!("usage: muse-link driver call <proc_id> <request-json> [--timeout-ms N]"))?;
                    ti += 2;
                } else {
                    anyhow::bail!("usage: muse-link driver call <proc_id> <request-json> [--timeout-ms N]");
                }
            }
            let request: serde_json::Value = serde_json::from_str(&args[2])
                .with_context(|| "parse request-json".to_string())?;
            let op = request
                .get("op")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!(
                    "request JSON must be an object with an \"op\" string; do not supply \"id\" (the CLI assigns and injects it)"
                ))?
                .to_string();
            let driver_id = fresh_driver_id();
            let encoded = link_core::driver::encode_request(driver_id, &op, request);
            let wid = link_core::new_id("driverwrite");
            send(&Msg::ProcWrite {
                id: wid.clone(),
                proc_id: args[1].clone(),
                data: format!("{encoded}\n"),
            });
            let mut written_ok = false;
            let mut write_done = false;
            while !write_done {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == wid => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcWritten { id: i, ok, .. } if i == wid => {
                        written_ok = ok;
                        write_done = true;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&wid) => {
                        print_error(&message, &code);
                        write_done = true;
                    }
                    _ => {}
                }
            }
            if !written_ok {
                // The write itself failed: the proc is unknown or
                // already exited (SPEC_DRIVER.md exit 5).
                eprintln!("driver call: proc {} not found or exited before answering", args[1]);
                5
            } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
            // Assigned exactly once, on the break path taken
            // out of the poll loop below.
            let result: i32;
            loop {
                if std::time::Instant::now() >= deadline {
                    eprintln!("driver call: timed out after {timeout_ms}ms waiting for response id={driver_id} from proc {}", args[1]);
                    result = 4;
                    break;
                }
                let tid = link_core::new_id("drivertail");
                send(&Msg::ProcTail { id: tid.clone(), proc_id: args[1].clone(), lines: 2000 });
                let mut tail: Option<(bool, String, Vec<String>)> = None;
                while tail.is_none() {
                    match recv!() {
                        Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == tid => {
                            print_approval(&approval_id, &capability, &detail);
                        }
                        Msg::ProcTailResult { id: i, found, status, lines, .. } if i == tid => {
                            tail = Some((found, status, lines));
                        }
                        Msg::Error { id: i, message, code } if i.as_deref() == Some(&tid) => {
                            print_error(&message, &code);
                            tail = Some((false, "error".to_string(), Vec::new()));
                        }
                        _ => {}
                    }
                }
                let (found, status, lines) = tail.unwrap();
                if !found {
                    eprintln!("driver call: proc {} not found on the device", args[1]);
                    result = 5;
                    break;
                }
                if let Some(resp) = link_core::driver::find_response(&lines, driver_id) {
                    println!("{resp}");
                    result = if resp.get("ok").and_then(|v| v.as_bool()) == Some(true) { 0 } else { 3 };
                    break;
                }
                if status == "exited" {
                    eprintln!("driver call: proc {} exited before answering", args[1]);
                    result = 5;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
            result
            }
        }
        "driver-stop" => {
            if args.len() < 2 {
                anyhow::bail!("usage: muse-link driver stop <proc_id>");
            }
            let id = link_core::new_id("driverstop");
            send(&Msg::ProcKill { id: id.clone(), proc_id: args[1].clone() });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ProcKilled { id: i, proc_id, ok } if i == id => {
                        println!("proc_kill {proc_id} ok={ok}");
                        break if ok { 0 } else { 1 };
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "mcp-list" => {
            let id = link_core::new_id("mcplist");
            send(&Msg::McpList { id: id.clone() });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::McpServers { id: i, servers, tools } if i == id => {
                        for s in servers {
                            println!("server: {s}");
                        }
                        for t in tools {
                            println!("tool: {t}");
                        }
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "mcp-call" => {
            if args.len() < 3 {
                anyhow::bail!("usage: muse-link mcp-call <server> <tool> <json-args>");
            }
            let call_args: serde_json::Value = if args.len() >= 4 {
                serde_json::from_str(&args[3])
                    .with_context(|| "parse json-args".to_string())?
            } else {
                serde_json::json!({})
            };
            let id = link_core::new_id("mcpcall");
            send(&Msg::McpCall {
                id: id.clone(),
                server: args[1].clone(),
                tool: args[2].clone(),
                args: call_args,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::McpResult { id: i, result } if i == id => {
                        println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "windows" => {
            let id = link_core::new_id("winlist");
            send(&Msg::WindowList { id: id.clone() });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::WindowListResult { id: i, windows } if i == id => {
                        for w in windows {
                            let mut flags = Vec::new();
                            if w.foreground { flags.push("foreground"); }
                            if w.visible { flags.push("visible"); }
                            if w.minimized { flags.push("minimized"); }
                            println!("{} [{}] {} {}", w.handle, flags.join(","), w.process, w.title);
                        }
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "window-raise" => {
            if args.len() < 2 {
                anyhow::bail!("usage: muse-link window-raise <selector>");
            }
            let selector = parse_selector(&args[1..].join(" "));
            let id = link_core::new_id("winraise");
            send(&Msg::WindowRaise { id: id.clone(), selector });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::WindowRaised { id: i, handle, title, process } if i == id => {
                        println!("window_raised {handle} \"{title}\" ({process})");
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "uia" => {
            let mut max_nodes: Option<u32> = None;
            let mut window: Option<link_core::protocol::WindowSelector> = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--max-nodes" && i + 1 < args.len() {
                    max_nodes = args[i + 1].parse().ok();
                    i += 2;
                } else if args[i] == "--window" && i + 1 < args.len() {
                    window = Some(parse_selector(&args[i + 1]));
                    i += 2;
                } else {
                    anyhow::bail!("usage: muse-link uia [--max-nodes N] [--window <selector>]");
                }
            }
            let id = link_core::new_id("uia");
            send(&Msg::UiaSnapshot {
                id: id.clone(),
                max_nodes,
                window,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::UiaTree { id: i, json, snapshot_id, .. } if i == id => {
                        eprintln!("snapshot_id: {snapshot_id}");
                        println!("{json}");
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "uia-act" => {
            if args.len() < 4 {
                anyhow::bail!("usage: muse-link uia-act <snapshot_id> <node> <action> [value]");
            }
            let node: u32 = args[2]
                .parse()
                .map_err(|_| anyhow::anyhow!("usage: muse-link uia-act <snapshot_id> <node> <action> [value]"))?;
            let action = args[3].clone();
            let id = link_core::new_id("uiact");
            send(&Msg::UiaAction {
                id: id.clone(),
                snapshot_id: args[1].clone(),
                node,
                action: action.clone(),
                value: args.get(4).cloned(),
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::UiaActionDone { id: i, action: a } if i == id => {
                        println!("uia_action {a} ok");
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "input" => {
            if args.len() < 3 {
                anyhow::bail!("usage: muse-link input click <x> <y> | input type <text> | input key <combo> | input scroll <x> <y> <delta>");
            }
            let kind = args[1].clone();
            let parse_i32 = |s: &str| -> Result<i32> {
                s.parse()
                    .map_err(|_| anyhow::anyhow!("usage: muse-link input {kind} <x> <y> [<delta>]"))
            };
            let (x, y, text, keys, delta) = match kind.as_str() {
                "click" | "double_click" | "right_click" => {
                    if args.len() < 4 {
                        anyhow::bail!("usage: muse-link input {kind} <x> <y>");
                    }
                    (Some(parse_i32(&args[2])?), Some(parse_i32(&args[3])?), None, None, None)
                }
                "type" => (None, None, Some(args[2..].join(" ")), None, None),
                "key" => (None, None, None, Some(args[2].clone()), None),
                "scroll" => {
                    if args.len() < 5 {
                        anyhow::bail!("usage: muse-link input scroll <x> <y> <delta>");
                    }
                    (
                        Some(parse_i32(&args[2])?),
                        Some(parse_i32(&args[3])?),
                        None,
                        None,
                        Some(parse_i32(&args[4])?),
                    )
                }
                other => anyhow::bail!("usage: muse-link input click|double_click|right_click|type|key|scroll ... (unknown kind: {other})"),
            };
            let id = link_core::new_id("input");
            send(&Msg::Input {
                id: id.clone(),
                kind: kind.clone(),
                x,
                y,
                text,
                keys,
                delta,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::InputDone { id: i, kind: k } if i == id => {
                        println!("input {k} ok");
                        break 0;
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "input-batch" => {
            if args.len() != 2 {
                anyhow::bail!("usage: muse-link input-batch <file.json>");
            }
            let text = std::fs::read_to_string(&args[1])
                .with_context(|| format!("read {}", args[1]))?;
            let steps: Vec<link_core::protocol::BatchStep> =
                serde_json::from_str(&text)
                    .with_context(|| format!("parse {} as a JSON array of steps", args[1]))?;
            let id = link_core::new_id("ibatch");
            send(&Msg::InputBatch {
                id: id.clone(),
                steps,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::InputBatchDone { id: i, results, failed_index, error } if i == id => {
                        let out = serde_json::json!({
                            "results": results,
                            "failed_index": failed_index,
                            "error": error,
                        });
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&out).unwrap_or_default()
                        );
                        break if failed_index.is_none() { 0 } else { 1 };
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "shot" => {
            let mut out_path = "screenshot.png".to_string();
            let mut max_width: Option<u32> = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--max-width" && i + 1 < args.len() {
                    max_width = args[i + 1].parse().ok();
                    i += 2;
                } else if !args[i].starts_with("--") {
                    out_path = args[i].clone();
                    i += 1;
                } else {
                    anyhow::bail!("usage: muse-link shot [out.png] [--max-width N]");
                }
            }
            let id = link_core::new_id("shot");
            send(&Msg::Screenshot {
                id: id.clone(),
                max_width,
            });
            loop {
                match recv!() {
                    Msg::ApprovalRequest { approval_id, request_id, capability, detail } if request_id == id => {
                        print_approval(&approval_id, &capability, &detail);
                    }
                    Msg::ScreenshotData { id: i, png_b64, width, height } if i == id => {
                        match link_core::gui::base64_decode(&png_b64) {
                            Ok(bytes) => {
                                std::fs::write(&out_path, &bytes)
                                    .with_context(|| format!("write {out_path}"))?;
                                println!(
                                    "wrote {out_path} ({width}x{height}, {} bytes)",
                                    bytes.len()
                                );
                                break 0;
                            }
                            Err(e) => {
                                eprintln!("error: bad screenshot payload: {e}");
                                break 1;
                            }
                        }
                    }
                    Msg::Error { id: i, message, code } if i.as_deref() == Some(&id) => {
                        print_error(&message, &code);
                        break 1;
                    }
                    _ => {}
                }
            }
        }
        "api-listen" => {
            // The one long-lived command: it owns the stream and
            // stdin until EOF (see api_listen.rs). `next` (the
            // pre-polled frame future) is dropped to release its
            // borrow of the stream.
            drop(next);
            api_listen::run(&send, stream, pending).await
        }
        other => anyhow::bail!("unknown subcommand: {other}"),
    };
    writer.abort();
    std::process::exit(code);
}
