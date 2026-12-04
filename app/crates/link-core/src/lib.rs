//! Muse PC link core: protocol, permission tiers, audit log, exec and
//! file services. Shared by the Tauri app (product) and the headless
//! agent (dev harness). Design: ../DESIGN.md (Phase 1, A3/A5/A10).

pub mod api;
pub mod audit;
pub mod device;
pub mod driver;
pub mod keys;
pub mod exec;
pub mod files;
pub mod gui;
pub mod health;
pub mod mcp;
pub mod procs;
pub mod protocol;
pub mod spawn;
pub mod tiers;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Once;

static CRYPTO_PROVIDER_INIT: Once = Once::new();

/// Install the process-level Rustls CryptoProvider (ring) exactly
/// once. Required before any `wss://` connection via
/// tokio-tungstenite/rustls 0.23: without an explicit provider,
/// rustls panics with "Could not automatically determine the
/// process-level CryptoProvider from Rustls crate features"
/// because the workspace enables rustls via
/// `rustls-tls-webpki-roots` without a provider feature.
/// `install_default` returns Err if a provider is already
/// installed; that case is ignored.
pub fn ensure_crypto_provider() {
    CRYPTO_PROVIDER_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Runtime link state shared across handlers. `paused` is the kill
/// switch: when true, every capability is refused at the core, no
/// matter what any client or agent asks for (A10: enforcement lives
/// in the app, never in the agent's judgment).
#[derive(Clone, Default)]
pub struct LinkState {
    pub paused: Arc<AtomicBool>,
}

impl LinkState {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    pub fn set_paused(&self, v: bool) {
        self.paused.store(v, Ordering::SeqCst);
    }
}

/// Monotonic-ish unique id for dev protocol messages. The atomic
/// counter keeps ids unique even for several minted in the same
/// millisecond by the same process (approval / proc ids).
pub fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    format!("{prefix}-{ms}-{}-{seq}", std::process::id())
}

pub fn now_ms() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
