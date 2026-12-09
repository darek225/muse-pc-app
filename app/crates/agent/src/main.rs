//! Headless device harness: runs the link-core Device runtime with
//! events printed to stderr. The Tauri app runs the same runtime
//! and renders the events in the Signal console instead.
//! Config via env: MUSE_RELAY_URL, MUSE_LINK_ID, MUSE_LINK_TOKEN,
//! MUSE_DEVICE_NAME, MUSE_AGENT_DATA.

use anyhow::Result;
use link_core::device::{Device, DeviceConfig, DeviceEvent};
use std::path::PathBuf;
use std::sync::Arc;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.into())
}

#[tokio::main]
async fn main() -> Result<()> {
    let data_dir = PathBuf::from(env_or(
        "MUSE_AGENT_DATA",
        &format!(
            "{}/.muse-pc/agent-data",
            std::env::var("HOME").unwrap_or_else(|_| ".".into())
        ),
    ));
    let approval_timeout_s: u64 = std::env::var("MUSE_APPROVAL_TIMEOUT_S")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(120);
    let ping_interval_s: u64 = std::env::var("MUSE_PING_INTERVAL_S")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(link_core::device::DEFAULT_PING_INTERVAL_S);
    let read_deadline_s: u64 = std::env::var("MUSE_READ_DEADLINE_S")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(link_core::device::DEFAULT_READ_DEADLINE_S);
    let cfg = DeviceConfig {
        relay_url: env_or("MUSE_RELAY_URL", link_core::device::DEFAULT_RELAY_URL),
        link_id: env_or("MUSE_LINK_ID", link_core::device::DEFAULT_LINK_ID),
        token: std::env::var("MUSE_LINK_TOKEN").map_err(|_| {
            anyhow::anyhow!(
                "relay token not configured: set the MUSE_LINK_TOKEN environment variable"
            )
        })?,
        device_name: env_or("MUSE_DEVICE_NAME", "DEV-PC"),
        data_dir,
        approval_timeout_s,
        ping_interval_s,
        read_deadline_s,
    };
    let device = Device::new(
        cfg,
        Arc::new(|ev: DeviceEvent| {
            eprintln!("[device] {ev:?}");
        }),
    )?;
    // Local agent-API endpoint (SPEC_API.md): serves programs on
    // this machine from the same device runtime.
    let _api_server = link_core::api::start(device.clone());
    device.run().await;
    Ok(())
}
