//! Device-side audit log: append-only JSONL. The device copy is
//! authoritative (DESIGN.md section 7). Records what happened,
//! never secret values (A10).

use anyhow::Result;
use serde::Serialize;
use std::path::PathBuf;
use tokio::sync::Mutex;

#[derive(Debug, Serialize)]
pub struct AuditEntry {
    pub ts_ms: u128,
    pub actor: String, // "client" | "device" | "user"
    pub action: String,
    pub detail: String,
}

pub struct AuditLog {
    path: PathBuf,
    inner: Mutex<()>,
}

impl AuditLog {
    pub fn new(data_dir: &std::path::Path) -> Self {
        Self {
            path: data_dir.join("audit.jsonl"),
            inner: Mutex::new(()),
        }
    }
    pub async fn record(&self, actor: &str, action: &str, detail: &str) -> Result<()> {
        let entry = AuditEntry {
            ts_ms: crate::now_ms(),
            actor: actor.to_string(),
            action: action.to_string(),
            detail: detail.to_string(),
        };
        let line = serde_json::to_string(&entry)?;
        let _guard = self.inner.lock().await;
        use tokio::io::AsyncWriteExt;
        let mut f = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await?;
        f.write_all(line.as_bytes()).await?;
        f.write_all(b"\n").await?;
        Ok(())
    }
    pub fn path(&self) -> &PathBuf {
        &self.path
    }
}
