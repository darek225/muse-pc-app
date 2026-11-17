//! File services. Writes keep a shadow copy of the previous
//! content (A5: every agent-modified file is restorable), stored
//! content-addressed by timestamp under the device data dir.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub async fn read_file(path: &str) -> Result<String> {
    tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("read {path}"))
}

pub async fn write_file(data_dir: &Path, path: &str, content: &str) -> Result<Option<String>> {
    let target = PathBuf::from(path);
    let mut shadow: Option<String> = None;
    if target.exists() {
        let prev = tokio::fs::read(&target).await?;
        let shadow_dir = data_dir.join("shadow");
        tokio::fs::create_dir_all(&shadow_dir).await?;
        let name = path.replace(['/', '\\', ':'], "_");
        let dest = shadow_dir.join(format!("{}-{}", crate::now_ms(), name));
        tokio::fs::write(&dest, &prev).await?;
        shadow = Some(dest.to_string_lossy().to_string());
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }
    tokio::fs::write(&target, content)
        .await
        .with_context(|| format!("write {path}"))?;
    Ok(shadow)
}

pub async fn list_dir(path: &str) -> Result<Vec<String>> {
    let mut rd = tokio::fs::read_dir(path)
        .await
        .with_context(|| format!("list {path}"))?;
    let mut out = Vec::new();
    while let Some(entry) = rd.next_entry().await? {
        let mut name = entry.file_name().to_string_lossy().to_string();
        if entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            name.push('/');
        }
        out.push(name);
    }
    out.sort();
    Ok(out)
}
