//! Wire protocol: JSON messages over one WSS connection, routed by
//! the relay per link_id. Production auth is OAuth + Ed25519 device
//! keys (M9); the dev harness uses a pairing token from the link
//! config, checked by the relay at hello.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    /// First frame on any connection.
    Hello {
        role: String, // "device" | "client"
        link_id: String,
        token: String,
        #[serde(default)]
        device_name: Option<String>,
    },
    Welcome {
        link_id: String,
        device_online: bool,
    },
    Error {
        #[serde(default)]
        id: Option<String>,
        message: String,
    },
    Ping,
    Pong,
    /// Client -> device: run a shell command, stream output back.
    Exec {
        id: String,
        cmd: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default = "default_timeout")]
        timeout_s: u64,
    },
    ExecOutput {
        id: String,
        stream: String, // "stdout" | "stderr"
        data: String,
    },
    ExecDone {
        id: String,
        exit_code: Option<i32>,
        #[serde(default)]
        timed_out: bool,
    },
    FileRead {
        id: String,
        path: String,
    },
    FileData {
        id: String,
        path: String,
        content: String,
    },
    FileWrite {
        id: String,
        path: String,
        content: String,
    },
    FileWritten {
        id: String,
        path: String,
        #[serde(default)]
        shadow: Option<String>,
    },
    FileList {
        id: String,
        path: String,
    },
    FileEntries {
        id: String,
        path: String,
        entries: Vec<String>,
    },
    StateGet {
        id: String,
    },
    State {
        id: String,
        paused: bool,
        device_name: String,
        os: String,
    },
    /// Control: pause or resume the link (kill switch). Enforced by
    /// the device core, audited on the device.
    SetPaused {
        paused: bool,
    },
}

fn default_timeout() -> u64 {
    300
}
