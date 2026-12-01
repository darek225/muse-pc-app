//! F1: rolling link connection log on the device host.
//!
//! `muse-link state` is an instant snapshot; when a link drops
//! overnight there was no record of when it went down or why
//! (the 2026-11-29 offline incident was diagnosed by hand).
//! The device now appends one line per connect/disconnect to
//! `connection-log.jsonl` in its data dir, capped at MAX_EVENTS
//! lines, and answers StateGet with the most recent events so
//! `muse-link health` can show current state plus history.

use std::path::{Path, PathBuf};

pub const LOG_FILE: &str = "connection-log.jsonl";
pub const MAX_EVENTS: usize = 200;

pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_FILE)
}

/// Append one event. Best-effort: a logging failure must never
/// break the link, so errors are swallowed. When the file grows
/// past MAX_EVENTS lines it is rewritten with only the newest
/// MAX_EVENTS, keeping the log bounded forever.
pub fn record(data_dir: &Path, event: &str, reason: &str) {
    let path = log_path(data_dir);
    let line = serde_json::json!({
        "ts_ms": crate::now_ms(),
        "event": event,
        "reason": reason,
    })
    .to_string();
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
    if let Ok(text) = std::fs::read_to_string(&path) {
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() > MAX_EVENTS {
            let keep = &lines[lines.len() - MAX_EVENTS..];
            let _ = std::fs::write(&path, keep.join("\n") + "\n");
        }
    }
}

/// The newest `n` events, oldest first, each formatted
/// "<ts_ms> <event> <reason>". A missing log reads as empty.
pub fn recent(data_dir: &Path, n: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(log_path(data_dir)) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..]
        .iter()
        .map(|l| match serde_json::from_str::<serde_json::Value>(l) {
            Ok(v) => format!(
                "{} {} {}",
                v.get("ts_ms").and_then(|t| t.as_u64()).unwrap_or(0),
                v.get("event").and_then(|t| t.as_str()).unwrap_or("?"),
                v.get("reason").and_then(|t| t.as_str()).unwrap_or("")
            )
            .trim_end()
            .to_string(),
            Err(_) => l.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("muse-health-{tag}-{}", crate::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn append_and_readback() {
        let dir = temp_dir("basic");
        record(&dir, "connected", "");
        record(&dir, "disconnected", "liveness: no frame from relay within 75s");
        record(&dir, "connected", "");
        let got = recent(&dir, 10);
        assert_eq!(got.len(), 3);
        assert!(got[0].ends_with("connected"), "{got:?}");
        assert!(got[1].contains("disconnected") && got[1].contains("liveness"), "{got:?}");
        assert!(got[2].ends_with("connected"), "{got:?}");
        // Asking for fewer returns the newest ones.
        let got = recent(&dir, 1);
        assert_eq!(got.len(), 1);
        assert!(got[0].ends_with("connected"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_is_capped() {
        let dir = temp_dir("cap");
        for i in 0..(MAX_EVENTS + 50) {
            record(&dir, "connected", &format!("n{i}"));
        }
        let text = std::fs::read_to_string(log_path(&dir)).unwrap();
        assert_eq!(text.lines().count(), MAX_EVENTS);
        let got = recent(&dir, 1);
        assert!(got[0].contains(&format!("n{}", MAX_EVENTS + 49)), "{got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_log_reads_empty() {
        let dir = temp_dir("missing");
        assert!(recent(&dir, 10).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
