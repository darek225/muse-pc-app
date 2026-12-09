//! Muse PC desktop shell (Tauri 2): runs the link-core Device
//! runtime in-process and renders its events in the Signal console.
//! The console's Pause toggle and the tray are the kill switch
//! (DESIGN.md Phase 1); tiers and audit live in link-core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use link_core::device::{Device, DeviceConfig, DeviceEvent};
use link_core::protocol::Decision;
use link_core::tiers::{Capability, Tier};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, State};

struct AppState {
    device: Arc<Device>,
    connected: Arc<AtomicBool>,
}

#[derive(serde::Serialize)]
struct LinkStateOut {
    connected: bool,
    paused: bool,
    device_name: String,
    link_id: String,
}

#[tauri::command]
fn link_state(state: State<AppState>) -> LinkStateOut {
    LinkStateOut {
        connected: state.connected.load(Ordering::SeqCst),
        paused: state.device.is_paused(),
        device_name: state.device.device_name().to_string(),
        link_id: state.device.link_id().to_string(),
    }
}

#[tauri::command]
async fn set_paused(state: State<'_, AppState>, paused: bool) -> Result<(), String> {
    state.device.set_paused(paused, "user").await;
    Ok(())
}

#[derive(serde::Serialize)]
struct PendingApprovalOut {
    approval_id: String,
    request_id: String,
    capability: String,
    detail: String,
}

#[tauri::command]
async fn pending_approvals(
    state: State<'_, AppState>,
) -> Result<Vec<PendingApprovalOut>, String> {
    Ok(state
        .device
        .pending_approvals()
        .await
        .into_iter()
        .map(|p| PendingApprovalOut {
            approval_id: p.approval_id,
            request_id: p.request_id,
            capability: p.capability,
            detail: p.detail,
        })
        .collect())
}

#[tauri::command]
async fn decide_approval(
    state: State<'_, AppState>,
    approval_id: String,
    decision: String,
) -> Result<bool, String> {
    let parsed = match decision.as_str() {
        "approve_once" => Decision::ApproveOnce,
        "approve_always" => Decision::ApproveAlways,
        "deny" => Decision::Deny,
        _ => return Err(format!("unknown decision: {decision}")),
    };
    Ok(state.device.decide_approval(&approval_id, parsed).await)
}

#[tauri::command]
async fn get_tiers(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    Ok(serde_json::to_value(state.device.get_tiers().await)
        .unwrap_or(serde_json::Value::Null))
}

#[tauri::command]
async fn set_tier(
    state: State<'_, AppState>,
    capability: String,
    tier: String,
) -> Result<(), String> {
    let cap = Capability::from_str(&capability)
        .ok_or_else(|| format!("unknown capability: {capability}"))?;
    let parsed = match tier.as_str() {
        "allow" => Tier::Allow,
        "ask" => Tier::Ask,
        "never" => Tier::Never,
        _ => return Err(format!("unknown tier: {tier}")),
    };
    state.device.set_tier(cap, parsed).await;
    Ok(())
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.into())
}

/// The Muse chat pane: a native child WebView loading muse.ai as a
/// top-level page inside the main window. An iframe embed is refused
/// by muse.ai's framing headers (verified on DAREK225 2026-11-17:
/// "muse.ai refused to connect"); a child WebView is a top-level
/// navigation, not a frame, so it loads the real Muse surface with
/// the user's own session: main chat and every side chat (DESIGN s13).
struct ChatState {
    webview: Arc<std::sync::Mutex<Option<tauri::Webview>>>,
    bounds_calls: Arc<std::sync::atomic::AtomicU64>,
    /// Latest bounds reported by the frontend; the deferred creator
    /// (scheduled on the main thread) reads these.
    pending_bounds: Arc<std::sync::Mutex<Option<(f64, f64, f64, f64)>>>,
    creating: Arc<std::sync::atomic::AtomicBool>,
}

/// Append a line to link/chat-pane.log in the app data dir. The pane
/// is native-only UI; without this log its failures are invisible
/// (verified 2026-11-18: pane blank on DAREK225, no trace anywhere).
fn pane_log(app: &tauri::AppHandle, msg: &str) {
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let dir = dir.join("link");
    let _ = std::fs::create_dir_all(&dir);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("chat-pane.log"))
    {
        let _ = writeln!(f, "{ts} {msg}");
    }
}

#[tauri::command]
fn chat_set_bounds(
    app: tauri::AppHandle,
    state: State<'_, ChatState>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let call_no = state
        .bounds_calls
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if call_no < 5 {
        pane_log(
            &app,
            &format!("bounds call {call_no}: x={x} y={y} w={width} h={height}"),
        );
    }
    {
        let guard = state.webview.lock().map_err(|e| e.to_string())?;
        if let Some(wv) = guard.as_ref() {
            if width < 10.0 || height < 10.0 {
                wv.hide().map_err(|e| e.to_string())?;
                return Ok(());
            }
            wv.show().map_err(|e| e.to_string())?;
            wv.set_position(tauri::LogicalPosition::new(x, y))
                .map_err(|e| e.to_string())?;
            wv.set_size(tauri::LogicalSize::new(width, height))
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    // First bounds report: create the pane. Creating it inline in
    // this command HANGS on Windows (verified 2026-11-18 on
    // DAREK225: add_child called from the command handler never
    // returned, no error, pane never attached). Creation is
    // deferred to a worker thread (below) and this command returns
    // at once; the frontend keeps reporting bounds, and the
    // creator reads the latest from pending_bounds when it runs.
    if width < 10.0 || height < 10.0 {
        return Ok(());
    }
    {
        let mut pb = state.pending_bounds.lock().map_err(|e| e.to_string())?;
        *pb = Some((x, y, width, height));
    }
    if state
        .creating
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return Ok(()); // creation already scheduled
    }
    // add_child blocks until the event loop performs the creation,
    // so calling it FROM the main thread (command handler or a
    // run_on_main_thread closure) deadlocks: both hung on DAREK225
    // (chat-pane.log 2026-11-18, two builds). A dedicated worker
    // thread leaves the event loop free to do the work.
    pane_log(&app, "spawning pane creator thread");
    let app2 = app.clone();
    let webview_slot = state.webview.clone();
    let pending = state.pending_bounds.clone();
    let creating = state.creating.clone();
    std::thread::spawn(move || {
        let finish = |creating: &Arc<std::sync::atomic::AtomicBool>| {
            creating.store(false, std::sync::atomic::Ordering::SeqCst);
        };
        let bounds = {
            let pb = pending.lock().ok();
            pb.and_then(|g| *g)
        };
        let Some((x, y, w, h)) = bounds else {
            pane_log(&app2, "creator ran with no pending bounds");
            finish(&creating);
            return;
        };
        let Some(window) = app2.get_window("main") else {
            pane_log(&app2, "creator: main window missing");
            finish(&creating);
            return;
        };
        let scale = window.scale_factor().unwrap_or(0.0);
        pane_log(
            &app2,
            &format!("creating pane on worker thread: x={x} y={y} w={w} h={h} scale={scale}"),
        );
        let chat_url = match tauri::Url::parse("https://muse.ai") {
            Ok(u) => u,
            Err(e) => {
                pane_log(&app2, &format!("chat url parse failed: {e}"));
                finish(&creating);
                return;
            }
        };
        // Dedicated WebView2 profile dir: the pane keeps its own
        // muse.ai session, and its environment never contends with
        // the console webview's environment.
        let profile_dir = app2
            .path()
            .app_data_dir()
            .map(|d| d.join("webview-chat"))
            .unwrap_or_default();
        let app3 = app2.clone();
        let builder = tauri::webview::WebviewBuilder::new(
            "chat",
            tauri::WebviewUrl::External(chat_url),
        )
        .data_directory(profile_dir)
        .on_page_load(move |_wv, payload| {
            pane_log(
                &app3,
                &format!(
                    "page_load {:?} {}",
                    payload.event(),
                    payload.url()
                ),
            );
        });
        match window.add_child(
            builder,
            tauri::LogicalPosition::new(x, y),
            tauri::LogicalSize::new(w, h),
        ) {
            Ok(wv) => {
                pane_log(&app2, "pane created ok");
                if let Ok(mut guard) = webview_slot.lock() {
                    *guard = Some(wv);
                }
            }
            Err(e) => {
                pane_log(&app2, &format!("create FAILED: {e}"));
            }
        }
        finish(&creating);
    });
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?.join("link");
            let device_name = std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .unwrap_or_else(|_| "THIS PC".into());
            let approval_timeout_s = std::env::var("MUSE_APPROVAL_TIMEOUT_S")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(120);
            let ping_interval_s = std::env::var("MUSE_PING_INTERVAL_S")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(link_core::device::DEFAULT_PING_INTERVAL_S);
            let read_deadline_s = std::env::var("MUSE_READ_DEADLINE_S")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(link_core::device::DEFAULT_READ_DEADLINE_S);
            // Fail closed: no default relay credential. Without an
            // explicitly configured token the app refuses to start
            // the link rather than connecting with a known string.
            let link_token = match std::env::var("MUSE_LINK_TOKEN") {
                Ok(v) if !v.is_empty() => v,
                _ => {
                    return Err(
                        "relay token not configured: set the MUSE_LINK_TOKEN environment variable"
                            .into(),
                    )
                }
            };
            let cfg = DeviceConfig {
                relay_url: env_or("MUSE_RELAY_URL", link_core::device::DEFAULT_RELAY_URL),
                link_id: env_or("MUSE_LINK_ID", link_core::device::DEFAULT_LINK_ID),
                token: link_token,
                device_name,
                data_dir,
                approval_timeout_s,
                ping_interval_s,
                read_deadline_s,
            };
            let handle = app.handle().clone();
            let connected = Arc::new(AtomicBool::new(false));
            let conn_flag = connected.clone();
            let device = Device::new(
                cfg,
                Arc::new(move |ev: DeviceEvent| {
                    match &ev {
                        DeviceEvent::Connected => conn_flag.store(true, Ordering::SeqCst),
                        DeviceEvent::Disconnected => {
                            conn_flag.store(false, Ordering::SeqCst)
                        }
                        _ => {}
                    }
                    let _ = handle.emit("device-event", ev);
                }),
            )?;
            app.manage(AppState {
                device: device.clone(),
                connected,
            });
            // Chat pane state: the child WebView itself is created
            // lazily on the frontend's first chat_set_bounds call
            // (creating it in setup panics on Windows, see the
            // command). The frontend keeps it glued to the center
            // panel's rect.
            app.manage(ChatState {
                webview: Arc::new(std::sync::Mutex::new(None)),
                bounds_calls: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                pending_bounds: Arc::new(std::sync::Mutex::new(None)),
                creating: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            });
            let runner = device.clone();
            tauri::async_runtime::spawn(async move {
                runner.run().await;
            });
            // Local agent-API endpoint (SPEC_API.md): local
            // programs submit tasks to the same device runtime
            // over 127.0.0.1; config in the data dir (api.json).
            // api::start tokio::spawns the server, so it must be
            // called from inside the async runtime, not setup.
            let api_device = device.clone();
            tauri::async_runtime::spawn(async move {
                let _api_server = link_core::api::start(api_device);
            });
            // Tray: status + pause + quit (Phase 1 kill switch surface).
            let toggle_item =
                MenuItem::with_id(app, "toggle_pause", "Pause / Resume link", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit Muse PC", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle_item, &quit_item])?;
            let _tray = TrayIconBuilder::new()
                .icon(app.default_window_icon().expect("window icon").clone())
                .tooltip("Muse PC — link unit")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "quit" => app.exit(0),
                    "toggle_pause" => {
                        let state = app.state::<AppState>();
                        let target = !state.device.is_paused();
                        let device = state.device.clone();
                        tauri::async_runtime::spawn(async move {
                            device.set_paused(target, "user").await;
                        });
                    }
                    _ => {}
                })
                .build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            link_state,
            set_paused,
            pending_approvals,
            decide_approval,
            get_tiers,
            set_tier,
            chat_set_bounds
        ])
        .run(tauri::generate_context!())
        .expect("error while running Muse PC");
}
