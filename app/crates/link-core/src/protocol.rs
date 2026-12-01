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
        /// Device Ed25519 public key, hex (device hellos only).
        #[serde(default)]
        pubkey: Option<String>,
        /// 6-digit pairing code: announced by the device, presented
        /// once by the first client (relay burns it, DESIGN s6).
        #[serde(default)]
        pairing_code: Option<String>,
        /// Client Ed25519 public key, hex (client hellos only). The
        /// relay pins it for the link when pairing completes (TOFU
        /// at pairing) and the device verifies signed frames
        /// against it (Slice E frame signing).
        #[serde(default)]
        client_pubkey: Option<String>,
    },
    /// Client -> device envelope for a signed request frame: payload
    /// is the exact JSON string of the inner Msg, sig the hex
    /// Ed25519 signature over the payload bytes by the paired
    /// client's key. The relay forwards/queues it like any request
    /// but never verifies; the device does (Slice E).
    Signed {
        payload: String,
        sig: String,
    },
    /// Relay -> device: the paired client's pinned public key
    /// (None clears the pin). Sent when pairing completes and
    /// re-sent on every device hello while a pin exists.
    ClientKey {
        #[serde(default)]
        pubkey: Option<String>,
    },
    /// Relay -> device: a pairing just completed. The device
    /// rotates its pairing code in response (new code, new
    /// pairing.json) and announces it back with PairingCode.
    PairingCompleted,
    /// Device -> relay only (never forwarded to clients): the
    /// device's current pairing code after a rotation.
    PairingCode {
        code: String,
    },
    Welcome {
        link_id: String,
        device_online: bool,
    },
    Error {
        #[serde(default)]
        id: Option<String>,
        message: String,
        /// Machine-readable failure class (B4): lets a client tell
        /// a signature refusal ("bad_signature" /
        /// "unsigned_request") apart from other errors and from a
        /// device that is simply offline. Absent on older peers
        /// and on errors that carry no class.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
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
        /// Recent link connection events from the device's
        /// rolling connection log (F1), oldest first, formatted
        /// "<ts_ms> <event> <reason>". Additive and optional:
        /// older devices omit it, older clients ignore it. Only
        /// `muse-link health` renders it; `state` output is
        /// unchanged.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent_events: Vec<String>,
    },
    /// Control: pause or resume the link (kill switch). Enforced by
    /// the device core, audited on the device.
    SetPaused {
        paused: bool,
    },
    /// Device -> clients + console: an Ask-tier request is waiting on
    /// a user decision (Phase 2, DESIGN.md sections 7/13). Approvals
    /// are relay-level objects: any signed-in surface may decide.
    ApprovalRequest {
        approval_id: String,
        /// Id of the request that is being gated (exec/file op id).
        request_id: String,
        capability: String, // "exec" | "file_read" | "file_write" | "gui"
        detail: String,
    },
    /// Any client/console -> device: decide a pending approval.
    ApprovalDecision {
        approval_id: String,
        decision: Decision,
    },
    /// Device -> clients + console: a pending approval was resolved
    /// (decided or timed out), so every surface can clear its card.
    ApprovalResolved {
        approval_id: String,
        decision: String, // Decision snake_case, or "timeout"
    },
    /// Client -> device: spawn a long-lived tracked process.
    ProcStart {
        id: String,
        cmd: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default = "default_timeout")]
        timeout_s: u64,
    },
    ProcStarted {
        id: String,
        proc_id: String,
    },
    ProcOutput {
        id: String,
        proc_id: String,
        stream: String,
        data: String,
    },
    ProcDone {
        id: String,
        proc_id: String,
        exit_code: Option<i32>,
        #[serde(default)]
        timed_out: bool,
    },
    ProcList {
        id: String,
    },
    ProcEntries {
        id: String,
        entries: Vec<ProcEntry>,
    },
    ProcKill {
        id: String,
        proc_id: String,
    },
    ProcKilled {
        id: String,
        proc_id: String,
        ok: bool,
    },
    /// Client -> device: recover the retained output tail of a
    /// tracked proc (SPEC_LONG_JOBS.md gap 1). `lines` caps how
    /// many of the newest retained lines come back.
    ProcTail {
        id: String,
        proc_id: String,
        #[serde(default = "default_tail_lines")]
        lines: u32,
    },
    /// Device -> client: proc_tail outcome. `found` false means the
    /// device has no entry for proc_id; the remaining fields are
    /// then empty/None. `status` is "running" or "exited".
    ProcTailResult {
        id: String,
        proc_id: String,
        found: bool,
        status: String,
        exit_code: Option<i32>,
        started_at: Option<u64>,
        last_output_at: Option<u64>,
        lines: Vec<String>,
    },
    /// Client -> device: write text to a tracked proc's stdin
    /// (SPEC_LONG_JOBS.md gap 4). Audit logs byte count only.
    ProcWrite {
        id: String,
        proc_id: String,
        data: String,
    },
    /// Device -> client: proc_write outcome; `bytes` is the number
    /// of bytes written to stdin.
    ProcWritten {
        id: String,
        proc_id: String,
        ok: bool,
        bytes: usize,
    },
    /// Client -> device: list configured MCP servers + their tools.
    McpList {
        id: String,
    },
    McpServers {
        id: String,
        servers: Vec<String>,
        tools: Vec<String>,
    },
    McpCall {
        id: String,
        server: String,
        tool: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    McpResult {
        id: String,
        result: serde_json::Value,
    },
    /// Client -> device: UI Automation snapshot of the foreground
    /// window (desktop root fallback), Phase 3 GUI slice. Gated on
    /// the `gui` tier like every other capability.
    UiaSnapshot {
        id: String,
        #[serde(default)]
        max_nodes: Option<u32>,
        #[serde(default)]
        window: Option<WindowSelector>,
    },
    /// Client -> device: enumerate top-level windows (metadata only).
    WindowList {
        id: String,
    },
    /// Device -> client: window list reply.
    WindowListResult {
        id: String,
        windows: Vec<WindowInfo>,
    },
    /// Client -> device: raise a window to foreground.
    WindowRaise {
        id: String,
        selector: WindowSelector,
    },
    /// Device -> client: window raised (verified foreground).
    WindowRaised {
        id: String,
        handle: i64,
        title: String,
        process: String,
    },
    /// Device -> client: the UIA element tree as a JSON string
    /// (node shape documented in gui.rs), with the walk's node
    /// count and whether the node cap truncated it.
    UiaTree {
        id: String,
        json: String,
        node_count: u32,
        truncated: bool,
        snapshot_id: String,
    },
    /// Client -> device: act on an element from a prior UIA
    /// snapshot (Phase 3 input slice). `node` is the pre-order
    /// index in that snapshot's tree; `action` is one of invoke,
    /// toggle, expand, collapse, select, set_value, focus.
    UiaAction {
        id: String,
        snapshot_id: String,
        node: u32,
        action: String,
        #[serde(default)]
        value: Option<String>,
    },
    /// Device -> client: a UiaAction completed.
    UiaActionDone {
        id: String,
        action: String,
    },
    /// Client -> device: raw input injection (Phase 3 input
    /// slice). `kind` is click, double_click, right_click, type,
    /// key, or scroll; only the fields for that kind are set.
    Input {
        id: String,
        kind: String,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        keys: Option<String>,
        #[serde(default)]
        delta: Option<i32>,
    },
    /// Device -> client: an Input completed.
    InputDone {
        id: String,
        kind: String,
    },
    /// Client -> device: a batch of input/uia steps executed
    /// sequentially on the device under ONE approval (latency
    /// amendment to SPEC_GUI_INPUT.md). Steps stop at the first
    /// error; see BatchStep.
    InputBatch {
        id: String,
        steps: Vec<BatchStep>,
    },
    /// Device -> client: batch outcome. `results` holds one entry
    /// per EXECUTED step (execution stops after the failing one);
    /// `failed_index`/`error` name the failing step when any.
    InputBatchDone {
        id: String,
        results: Vec<StepResult>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failed_index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Client -> device: screenshot of the full virtual desktop,
    /// downscaled to at most max_width pixels wide.
    Screenshot {
        id: String,
        #[serde(default)]
        max_width: Option<u32>,
    },
    /// Device -> client: PNG screenshot, base64-encoded, with the
    /// encoded image's dimensions (after downscale).
    ScreenshotData {
        id: String,
        png_b64: String,
        width: u32,
        height: u32,
    },
    /// Client -> device: subscribe to local-API tasks
    /// (SPEC_API.md, amended 2026-11-26: the agent IS the API
    /// backend). The relay broadcasts device frames to all
    /// clients on the link; subscribing tells the device an agent
    /// is listening and willing to answer ApiTask frames. Clients
    /// re-send periodically as a lease heartbeat. A request frame:
    /// signed while a client key is pinned, like every request.
    ApiSubscribe {
        id: String,
    },
    /// Device -> clients: a local-API prompt routed to the agent
    /// (SPEC_API.md). `depth` is "fast" (single lightweight agent
    /// pass) or "full" (full agent turn); same backend, two
    /// depths. Any subscribed client may answer; the answering
    /// stream is ApiChunk frames closed by one ApiResult with the
    /// same id.
    ApiTask {
        id: String,
        prompt: String,
        depth: String,
    },
    /// Client -> device: one streamed chunk of the agent's
    /// answer to an ApiTask. The device forwards it to the
    /// waiting local API caller as it arrives. A request frame
    /// (signed while pinned).
    ApiChunk {
        id: String,
        text: String,
    },
    /// Client -> device: the agent escalates a depth="fast" task
    /// to a full turn, mid-answer, under the SAME task id
    /// (SPEC_API.md). The device notifies the local caller
    /// (`escalated`) and keeps streaming the task. A request
    /// frame (signed while pinned).
    ApiEscalate {
        id: String,
    },
    /// Client -> device: the agent's final frame for an ApiTask,
    /// closing the stream. `text`, when present, is delivered to
    /// the local caller as a final chunk before completion. A
    /// request frame (signed while pinned).
    ApiResult {
        id: String,
        #[serde(default)]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub handle: i64,
    pub title: String,
    pub process: String,
    pub pid: u32,
    pub rect: [i32; 4],
    pub foreground: bool,
    pub visible: bool,
    pub minimized: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WindowSelector {
    #[serde(default)]
    pub handle: Option<i64>,
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default)]
    pub title_contains: Option<String>,
}

/// One tracked-proc entry in a ProcEntries reply
/// (SPEC_LONG_JOBS.md gap 2: stuck-detection metadata).
/// `status` is "running" or "exited"; `exit_code` is None while
/// running; `last_output_at` is None until the proc emits a line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcEntry {
    pub proc_id: String,
    pub cmd: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub started_at: u64,
    pub last_output_at: Option<u64>,
    #[serde(default)]
    pub timed_out: bool,
}

/// One step of an InputBatch, discriminated by `kind` in JSON.
/// The click/type/key/scroll shapes mirror the single `input`
/// request bodies; `wait` and `uia_action` are batch-only kinds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BatchStep {
    Click { x: i32, y: i32 },
    DoubleClick { x: i32, y: i32 },
    RightClick { x: i32, y: i32 },
    Type { text: String },
    Key { keys: String },
    Scroll { x: i32, y: i32, delta: i32 },
    Wait { ms: u64 },
    UiaAction {
        snapshot_id: String,
        node: u32,
        action: String,
        #[serde(default)]
        value: Option<String>,
    },
}

/// Per-step outcome inside InputBatchDone: `{"ok":true}` or
/// `{"ok":false,"error":"..."}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A user's decision on an approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    ApproveOnce,
    ApproveAlways,
    Deny,
}

impl Decision {
    pub fn as_str(&self) -> &'static str {
        match self {
            Decision::ApproveOnce => "approve_once",
            Decision::ApproveAlways => "approve_always",
            Decision::Deny => "deny",
        }
    }
}

fn default_timeout() -> u64 {
    300
}

fn default_tail_lines() -> u32 {
    200
}
