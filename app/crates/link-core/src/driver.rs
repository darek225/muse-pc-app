//! Persistent driver wire protocol (SPEC_DRIVER.md).
//!
//! A resident driver proc (jobs/blender_driver.py inside Blender,
//! jobs/pycom_driver.py in CPython) speaks a line protocol over
//! its proc stdin/stdout, carried by proc_start / proc_write /
//! proc_tail:
//!
//! - On startup the driver prints a ready line: the sentinel
//!   followed by `{"id":0,"ok":true,"ready":true,...}`.
//! - For each request line on stdin (one JSON object
//!   `{"id": <int>, "op": <string>, ...}`) it prints exactly one
//!   response line on stdout: the sentinel followed by a JSON
//!   object `{"id": <echoed id>, "ok": bool, ...}`.
//!
//! Non-driver stdout noise (Blender banners, render progress,
//! snippet prints that escape capture) never carries the
//! sentinel, so the client filters by sentinel + id. This module
//! is the shared encode/find half of that protocol; the drivers
//! themselves are stdlib-only Python and implement the same
//! contract independently.

/// Prefix of every driver protocol line on the driver's stdout.
pub const SENTINEL: &str = "@@DRIVER@@ ";

/// Encode one request line (no trailing newline; proc_write adds
/// it). `extra`'s object fields are merged into the request
/// object alongside `id` and `op`; a non-object `extra` (other
/// than null) rides under an "args" field so nothing is lost.
pub fn encode_request(id: u64, op: &str, extra: serde_json::Value) -> String {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), serde_json::Value::Number(id.into()));
    obj.insert("op".into(), serde_json::Value::String(op.to_string()));
    match extra {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                // The caller's extra never overrides the assigned
                // id or the op: those are the routing fields.
                if k != "id" && k != "op" {
                    obj.insert(k, v);
                }
            }
        }
        serde_json::Value::Null => {}
        other => {
            obj.insert("args".into(), other);
        }
    }
    serde_json::Value::Object(obj).to_string()
}

/// Find the response for request `id` in retained output `lines`:
/// the first line that starts with the sentinel, whose remainder
/// parses as a JSON object, and whose "id" equals `id`. Noise
/// lines, sentinel lines with malformed JSON, and responses for
/// other ids are skipped. Returns None when no line matches.
pub fn find_response(lines: &[String], id: u64) -> Option<serde_json::Value> {
    for line in lines {
        let Some(rest) = line.strip_prefix(SENTINEL) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(rest) else {
            continue;
        };
        if value.get("id").and_then(|v| v.as_u64()) == Some(id) {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{encode_request, find_response, SENTINEL};
    use serde_json::json;

    fn resp_line(id: u64, extra: serde_json::Value) -> String {
        let mut obj = serde_json::Map::new();
        obj.insert("id".into(), json!(id));
        if let serde_json::Value::Object(map) = extra {
            for (k, v) in map {
                obj.insert(k, v);
            }
        }
        format!("{SENTINEL}{}", serde_json::Value::Object(obj))
    }

    #[test]
    fn find_response_matches_sentinel_and_id() {
        let lines = vec![
            "Blender 4.2.3 (hash abc)".to_string(),
            resp_line(7, json!({"ok": true, "pong": true})),
            resp_line(7, json!({"ok": true, "pong": "second"})),
        ];
        let found = find_response(&lines, 7).expect("response for id 7");
        assert_eq!(found["ok"], json!(true));
        // First match wins.
        assert_eq!(found["pong"], json!(true));
    }

    #[test]
    fn find_response_ignores_noise_lines() {
        // Lines that merely mention the sentinel mid-line, or
        // carry driver-shaped JSON without the sentinel, are
        // noise, not responses.
        let lines = vec![
            format!("noise {SENTINEL}{{\"id\": 3, \"ok\": true}}"),
            "{\"id\": 3, \"ok\": true}".to_string(),
            "plain output".to_string(),
        ];
        assert!(find_response(&lines, 3).is_none());
    }

    #[test]
    fn find_response_ignores_wrong_id() {
        let lines = vec![
            resp_line(1, json!({"ok": true})),
            resp_line(2, json!({"ok": false})),
        ];
        assert!(find_response(&lines, 3).is_none());
        let found = find_response(&lines, 2).expect("response for id 2");
        assert_eq!(found["ok"], json!(false));
    }

    #[test]
    fn find_response_skips_malformed_json() {
        let lines = vec![
            format!("{SENTINEL}not json at all"),
            format!("{SENTINEL}{{\"id\": 5, \"ok\": "),
            format!("{SENTINEL}[1, 2, 3]"),
            resp_line(5, json!({"ok": true})),
        ];
        let found = find_response(&lines, 5).expect("valid response after malformed lines");
        assert_eq!(found["ok"], json!(true));
    }

    #[test]
    fn find_response_empty_and_ready_line() {
        assert!(find_response(&[], 0).is_none());
        // The startup ready line is the id-0 response.
        let lines = vec![resp_line(0, json!({"ok": true, "ready": true}))];
        let found = find_response(&lines, 0).expect("ready line");
        assert_eq!(found["ready"], json!(true));
    }

    #[test]
    fn encode_request_round_trip() {
        let line = encode_request(42, "exec", json!({"code": "x = 1"}));
        assert!(!line.contains('\n'), "request must be one line");
        let parsed: serde_json::Value = serde_json::from_str(&line).expect("valid JSON");
        assert_eq!(parsed["id"], json!(42));
        assert_eq!(parsed["op"], json!("exec"));
        assert_eq!(parsed["code"], json!("x = 1"));
        // And the encoded shape is findable as a response shape:
        // a driver echoing the request id answers find_response.
        let lines = vec![format!("{SENTINEL}{line}")];
        assert!(find_response(&lines, 42).is_some());
    }

    #[test]
    fn encode_request_extra_cannot_override_id_or_op() {
        let line = encode_request(9, "ping", json!({"id": 1, "op": "exec", "x": 2}));
        let parsed: serde_json::Value = serde_json::from_str(&line).expect("valid JSON");
        assert_eq!(parsed["id"], json!(9));
        assert_eq!(parsed["op"], json!("ping"));
        assert_eq!(parsed["x"], json!(2));
    }
}
