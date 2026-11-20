//! GUI capabilities (Phase 3, DESIGN.md capability levels 4-5):
//! a UI Automation snapshot of the foreground window and a GDI
//! screenshot of the virtual desktop. Both run on the device,
//! gated by the `gui` tier in device.rs exactly like exec; this
//! module only does the platform work.
//!
//! UIA node JSON shape (stable contract, SPEC_PHASE3_GUI.md):
//! `{name, control_type, automation_id, class_name,
//!   rect: [x, y, w, h], enabled, offscreen, children: [...]}`.
//! The walk is capped (default 400 nodes); `truncated` reports
//! whether the cap cut the walk short.
//!
//! Windows code sits behind `#[cfg(windows)]`; every other
//! platform gets the clean error `gui not supported on this
//! platform` so callers can tell "device cannot" apart from a
//! refusal. UIA/GDI calls run inside `tokio::task::spawn_blocking`
//! with COM initialized on that thread (UIA is COM; it must never
//! run on an async worker thread).

pub const DEFAULT_MAX_NODES: u32 = 400;
pub const DEFAULT_MAX_WIDTH: u32 = 1280;
pub const UNSUPPORTED: &str = "gui not supported on this platform";
/// Cap on `input type` text, in chars (SPEC_GUI_INPUT.md).
pub const MAX_TYPE_CHARS: usize = 4096;
/// How long a UIA snapshot stays actionable, in milliseconds.
pub const SNAPSHOT_TTL_MS: u128 = 120_000;
/// Max snapshots kept in the device-side cache (LRU eviction).
pub const MAX_SNAPSHOTS: usize = 8;

/// Outcome of a successful UIA snapshot: the tree JSON plus walk
/// statistics (the only parts the audit log may record).
pub struct UiaOutcome {
    pub json: String,
    pub node_count: u32,
    pub truncated: bool,
    pub snapshot_id: String,
}

/// What the platform imp returns for a snapshot: the tree plus,
/// per node index, the (name, control_type) descriptor the
/// cross-platform snapshot store caches for approval details.
/// The Windows imp additionally stores the live elements itself.
pub struct ImpSnapshot {
    pub json: String,
    pub node_count: u32,
    pub truncated: bool,
    pub descriptors: Vec<NodeDescriptor>,
}

/// One node's approval-facing descriptor (never tree content
/// beyond name + control type, which approvals already show).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeDescriptor {
    pub name: String,
    pub control_type: String,
}

/// Outcome of a successful screenshot: PNG bytes plus the encoded
/// image's dimensions (after downscale).
pub struct ShotOutcome {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub fn match_window_selector<'a>(
    windows: &'a [crate::protocol::WindowInfo],
    selector: &crate::protocol::WindowSelector,
) -> Result<&'a crate::protocol::WindowInfo, String> {
    if let Some(h) = selector.handle {
        return windows
            .iter()
            .find(|w| w.handle == h)
            .ok_or_else(|| "window_not_found".to_string());
    }
    if let Some(p) = &selector.process {
        if !p.is_empty() {
            return windows
                .iter()
                .find(|w| w.process.eq_ignore_ascii_case(p))
                .ok_or_else(|| "window_not_found".to_string());
        }
    }
    if let Some(t) = &selector.title_contains {
        if !t.is_empty() {
            let needle = t.to_lowercase();
            return windows
                .iter()
                .find(|w| w.title.to_lowercase().contains(&needle))
                .ok_or_else(|| "window_not_found".to_string());
        }
    }
    Err("window_not_found".to_string())
}

pub fn raise_outcome(target_handle: i64, foreground_handle: i64) -> Result<(), String> {
    if target_handle == foreground_handle && target_handle != 0 {
        Ok(())
    } else {
        Err(format!(
            "raise_refused: foreground is {foreground_handle}, target was {target_handle}"
        ))
    }
}

pub async fn window_list() -> Result<Vec<crate::protocol::WindowInfo>, String> {
    imp::window_list().await
}

pub async fn window_raise(
    selector: crate::protocol::WindowSelector,
) -> Result<crate::protocol::WindowInfo, String> {
    // On non-Windows, return UNSUPPORTED before selector matching
    // so Linux contract matches other GUI ops.
    imp::window_raise(selector).await
}

pub async fn uia_snapshot(
    max_nodes: Option<u32>,
    window: Option<crate::protocol::WindowSelector>,
) -> Result<UiaOutcome, String> {
    let cap = max_nodes.filter(|n| *n > 0).unwrap_or(DEFAULT_MAX_NODES);
    let snapshot_id = crate::new_id("snap");
    let imp_out = imp::uia_snapshot(cap, &snapshot_id, window).await?;
    // Cache the descriptors so uia_action approvals can name the
    // target; drop the live elements of any evicted snapshot.
    let evicted = {
        let mut store = snapshot_store().lock().unwrap();
        store.insert(snapshot_id.clone(), imp_out.descriptors, crate::now_ms())
    };
    for id in evicted {
        imp::drop_elements(&id);
    }
    Ok(UiaOutcome {
        json: imp_out.json,
        node_count: imp_out.node_count,
        truncated: imp_out.truncated,
        snapshot_id,
    })
}

pub async fn uia_action(
    snapshot_id: &str,
    node: u32,
    action: &str,
    value: Option<String>,
) -> Result<(), String> {
    match action {
        "invoke" | "toggle" | "expand" | "collapse" | "select" | "focus" => {}
        "set_value" => {
            if value.is_none() {
                return Err("set_value requires a value".into());
            }
        }
        other => return Err(format!("unknown uia action: {other}")),
    }
    imp::uia_action(snapshot_id, node, action, value).await
}

pub async fn send_input(req: InputRequest) -> Result<(), String> {
    // Validation runs BEFORE the platform imp so a bad combo or
    // an over-cap type errors identically on every platform
    // (on non-Windows, valid requests then hit UNSUPPORTED).
    let validated = validate_input(&req)?;
    imp::send_input(validated).await
}

// ----- snapshot metadata store (pure, clock injected) -----

struct SnapshotEntry {
    descriptors: Vec<NodeDescriptor>,
    created_ms: u128,
    last_used_ms: u128,
}

/// Cache of snapshot descriptors: snapshot_id -> per-node
/// descriptors. TTL is measured from creation; eviction beyond
/// MAX_SNAPSHOTS is LRU on last_used_ms, which descriptor hits
/// refresh. All times are passed in so tests can inject a clock.
pub struct SnapshotStore {
    entries: std::collections::HashMap<String, SnapshotEntry>,
}

impl SnapshotStore {
    pub fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
        }
    }

    fn expired(entry: &SnapshotEntry, now_ms: u128) -> bool {
        now_ms.saturating_sub(entry.created_ms) > SNAPSHOT_TTL_MS
    }

    /// Insert a snapshot's descriptors; returns the ids evicted
    /// by this insert (expired entries first, then LRU overflow).
    pub fn insert(
        &mut self,
        id: String,
        descriptors: Vec<NodeDescriptor>,
        now_ms: u128,
    ) -> Vec<String> {
        let mut evicted = self.prune(now_ms);
        self.entries.insert(
            id,
            SnapshotEntry {
                descriptors,
                created_ms: now_ms,
                last_used_ms: now_ms,
            },
        );
        while self.entries.len() > MAX_SNAPSHOTS {
            let lru = self
                .entries
                .iter()
                .min_by_key(|(_, e)| (e.last_used_ms, e.created_ms))
                .map(|(k, _)| k.clone());
            match lru {
                Some(k) => {
                    self.entries.remove(&k);
                    evicted.push(k);
                }
                None => break,
            }
        }
        evicted
    }

    /// Look up one node's descriptor. Unknown or expired id ->
    /// Err("snapshot_expired"); node past the tree -> Err(
    /// "node_not_found"). A hit refreshes the LRU position.
    pub fn descriptor(
        &mut self,
        id: &str,
        node: u32,
        now_ms: u128,
    ) -> Result<NodeDescriptor, String> {
        let entry = match self.entries.get(id) {
            Some(e) => e,
            None => return Err("snapshot_expired".into()),
        };
        if Self::expired(entry, now_ms) {
            self.entries.remove(id);
            return Err("snapshot_expired".into());
        }
        let desc = entry
            .descriptors
            .get(node as usize)
            .cloned()
            .ok_or_else(|| "node_not_found".to_string())?;
        if let Some(e) = self.entries.get_mut(id) {
            e.last_used_ms = now_ms;
        }
        Ok(desc)
    }

    /// Drop every expired snapshot; returns the dropped ids.
    pub fn prune(&mut self, now_ms: u128) -> Vec<String> {
        let dead: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, e)| Self::expired(e, now_ms))
            .map(|(k, _)| k.clone())
            .collect();
        for k in &dead {
            self.entries.remove(k);
        }
        dead
    }
}

impl Default for SnapshotStore {
    fn default() -> Self {
        Self::new()
    }
}

fn snapshot_store() -> &'static std::sync::Mutex<SnapshotStore> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<SnapshotStore>> =
        std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(SnapshotStore::new()))
}

/// (name, control_type) for a snapshot node, for approval
/// details. None on unknown/expired snapshot or missing node.
pub fn snapshot_descriptor(snapshot_id: &str, node: u32) -> Option<(String, String)> {
    snapshot_descriptor_result(snapshot_id, node).ok().map(|d| (d.name, d.control_type))
}

/// Result form of snapshot_descriptor: distinguishes
/// snapshot_expired from node_not_found for error reporting.
pub fn snapshot_descriptor_result(
    snapshot_id: &str,
    node: u32,
) -> Result<NodeDescriptor, String> {
    let mut store = snapshot_store()
        .lock()
        .map_err(|_| "snapshot store poisoned".to_string())?;
    store.descriptor(snapshot_id, node, crate::now_ms())
}

// ----- key combo parser (pure) -----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: String,
}

/// Parse a key combo like "ctrl+shift+esc": '+'-separated,
/// case-insensitive; modifiers ctrl/alt/shift/win (each at most
/// once) plus exactly one key from the allowlist.
pub fn parse_key_combo(s: &str) -> Result<ParsedKey, String> {
    if s.trim().is_empty() {
        return Err("empty key combo".into());
    }
    let mut parsed = ParsedKey {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
        key: String::new(),
    };
    let mut have_key = false;
    for raw in s.split('+') {
        let tok = raw.trim().to_lowercase();
        if tok.is_empty() {
            return Err(format!("empty token in key combo: {s}"));
        }
        match tok.as_str() {
            "ctrl" | "alt" | "shift" | "win" => {
                let slot = match tok.as_str() {
                    "ctrl" => &mut parsed.ctrl,
                    "alt" => &mut parsed.alt,
                    "shift" => &mut parsed.shift,
                    _ => &mut parsed.win,
                };
                if *slot {
                    return Err(format!("duplicate modifier: {tok}"));
                }
                *slot = true;
            }
            _ => {
                if have_key {
                    return Err(format!("more than one key in combo: {s}"));
                }
                if !is_allowed_key(&tok) {
                    return Err(format!("unknown key: {tok}"));
                }
                parsed.key = tok;
                have_key = true;
            }
        }
    }
    if !have_key {
        return Err("key combo has no key (modifier-only)".into());
    }
    Ok(parsed)
}

fn is_allowed_key(tok: &str) -> bool {
    let named = matches!(
        tok,
        "enter"
            | "tab"
            | "esc"
            | "space"
            | "backspace"
            | "delete"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
    );
    if named {
        return true;
    }
    let bytes = tok.as_bytes();
    if bytes.len() == 1 {
        return bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    }
    // f1..f12
    if bytes.len() >= 2 && bytes[0] == b'f' {
        if let Ok(n) = tok[1..].parse::<u32>() {
            return (1..=12).contains(&n) && tok == format!("f{n}");
        }
    }
    false
}

// ----- raw input validation (pure) -----

#[derive(Debug, Clone)]
pub struct InputRequest {
    pub kind: String,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub text: Option<String>,
    pub keys: Option<String>,
    pub delta: Option<i32>,
}

/// A validated input request, ready for the platform imp. The
/// key variant carries the parsed combo so the imp never
/// re-parses (and can never send an unvalidated key).
#[derive(Debug, Clone)]
pub enum ValidatedInput {
    Click { x: i32, y: i32 },
    DoubleClick { x: i32, y: i32 },
    RightClick { x: i32, y: i32 },
    Type { text: String },
    Key { parsed: ParsedKey },
    Scroll { x: i32, y: i32, delta: i32 },
}

pub fn validate_input(req: &InputRequest) -> Result<ValidatedInput, String> {
    fn coords(req: &InputRequest) -> Result<(i32, i32), String> {
        match (req.x, req.y) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => Err(format!("input {} requires x and y", req.kind)),
        }
    }
    match req.kind.as_str() {
        "click" => {
            let (x, y) = coords(req)?;
            Ok(ValidatedInput::Click { x, y })
        }
        "double_click" => {
            let (x, y) = coords(req)?;
            Ok(ValidatedInput::DoubleClick { x, y })
        }
        "right_click" => {
            let (x, y) = coords(req)?;
            Ok(ValidatedInput::RightClick { x, y })
        }
        "type" => {
            let text = req
                .text
                .clone()
                .ok_or_else(|| "input type requires text".to_string())?;
            let n = text.chars().count();
            if n > MAX_TYPE_CHARS {
                return Err(format!(
                    "input type text too long: {n} chars (cap {MAX_TYPE_CHARS})"
                ));
            }
            Ok(ValidatedInput::Type { text })
        }
        "key" => {
            let keys = req
                .keys
                .clone()
                .ok_or_else(|| "input key requires keys".to_string())?;
            let parsed = parse_key_combo(&keys)?;
            Ok(ValidatedInput::Key { parsed })
        }
        "scroll" => {
            let (x, y) = coords(req)?;
            let delta = req
                .delta
                .ok_or_else(|| "input scroll requires delta".to_string())?;
            Ok(ValidatedInput::Scroll { x, y, delta })
        }
        other => Err(format!("unknown input kind: {other}")),
    }
}

// ----- input batch (pure: digest + validation) -----

/// Max steps in one InputBatch (SPEC_GUI_INPUT.md amendment).
pub const MAX_BATCH_STEPS: usize = 50;
/// Cap on a single batch `wait` step, in milliseconds.
pub const MAX_WAIT_MS: u64 = 10_000;

/// The InputRequest for a batch step's input kinds; None for
/// wait/uia_action steps (device executes those directly).
pub fn batch_step_input_request(step: &crate::protocol::BatchStep) -> Option<InputRequest> {
    use crate::protocol::BatchStep;
    let (kind, x, y, text, keys, delta) = match step {
        BatchStep::Click { x, y } => ("click", Some(*x), Some(*y), None, None, None),
        BatchStep::DoubleClick { x, y } => {
            ("double_click", Some(*x), Some(*y), None, None, None)
        }
        BatchStep::RightClick { x, y } => {
            ("right_click", Some(*x), Some(*y), None, None, None)
        }
        BatchStep::Type { text } => ("type", None, None, Some(text.clone()), None, None),
        BatchStep::Key { keys } => ("key", None, None, None, Some(keys.clone()), None),
        BatchStep::Scroll { x, y, delta } => {
            ("scroll", Some(*x), Some(*y), None, None, Some(*delta))
        }
        BatchStep::Wait { .. } | BatchStep::UiaAction { .. } => return None,
    };
    Some(InputRequest {
        kind: kind.to_string(),
        x,
        y,
        text,
        keys,
        delta,
    })
}

/// One-line digest fragment for a batch step, for approval
/// details and audit. Typed text NEVER appears: a type step is
/// only its char count. `resolve` maps (snapshot_id, node) to a
/// cached element's (name, control_type) when available.
pub fn batch_step_digest(
    step: &crate::protocol::BatchStep,
    resolve: &dyn Fn(&str, u32) -> Option<(String, String)>,
) -> String {
    use crate::protocol::BatchStep;
    match step {
        BatchStep::Click { .. } => "click".to_string(),
        BatchStep::DoubleClick { .. } => "double_click".to_string(),
        BatchStep::RightClick { .. } => "right_click".to_string(),
        BatchStep::Scroll { .. } => "scroll".to_string(),
        BatchStep::Type { text } => format!("type({} chars)", text.chars().count()),
        BatchStep::Key { keys } => format!("key {keys}"),
        BatchStep::Wait { ms } => format!("wait {ms}ms"),
        BatchStep::UiaAction {
            snapshot_id,
            node,
            action,
            ..
        } => match resolve(snapshot_id, *node) {
            Some((name, _)) => format!("uia {action} '{name}'"),
            None => format!("uia {action} node {node}"),
        },
    }
}

/// The full batch digest: step fragments joined with ", ".
pub fn batch_digest(
    steps: &[crate::protocol::BatchStep],
    resolve: &dyn Fn(&str, u32) -> Option<(String, String)>,
) -> String {
    steps
        .iter()
        .map(|s| batch_step_digest(s, resolve))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Validate a whole batch BEFORE approval, so an approval never
/// covers a batch the device would refuse to run: step-count
/// cap, per-step input validation, wait cap, set_value shape.
pub fn validate_batch(steps: &[crate::protocol::BatchStep]) -> Result<(), String> {
    use crate::protocol::BatchStep;
    if steps.is_empty() {
        return Err("input_batch has no steps".into());
    }
    if steps.len() > MAX_BATCH_STEPS {
        return Err(format!(
            "input_batch exceeds {MAX_BATCH_STEPS} steps ({} given)",
            steps.len()
        ));
    }
    for (i, step) in steps.iter().enumerate() {
        match step {
            BatchStep::Wait { ms } => {
                if *ms > MAX_WAIT_MS {
                    return Err(format!(
                        "input_batch step {i}: wait {ms}ms exceeds cap {MAX_WAIT_MS}ms"
                    ));
                }
            }
            BatchStep::UiaAction {
                action, value, ..
            } => match action.as_str() {
                "invoke" | "toggle" | "expand" | "collapse" | "select" | "focus" => {}
                "set_value" => {
                    if value.is_none() {
                        return Err(format!(
                            "input_batch step {i}: set_value requires a value"
                        ));
                    }
                }
                other => {
                    return Err(format!(
                        "input_batch step {i}: unknown uia action: {other}"
                    ));
                }
            },
            _ => {
                let req = batch_step_input_request(step)
                    .ok_or_else(|| format!("input_batch step {i}: unhandled step kind"))?;
                validate_input(&req)
                    .map_err(|e| format!("input_batch step {i}: {e}"))?;
            }
        }
    }
    Ok(())
}

pub async fn screenshot(max_width: Option<u32>) -> Result<ShotOutcome, String> {
    let max_width = max_width.filter(|n| *n > 0).unwrap_or(DEFAULT_MAX_WIDTH);
    imp::screenshot(max_width).await
}

/// Standard base64 (RFC 4648, padded). Hand-rolled so the link
/// core needs no extra dependency for one codec; the CLI decodes
/// screenshot payloads with the matching decoder.
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    fn val(c: u8) -> Result<u32, String> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((c - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte: {c:#x}")),
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        let mut n: u32 = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if c == b'=' { 0 } else { val(c)? };
            n |= v << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

#[cfg(not(windows))]
mod imp {
    use super::{ImpSnapshot, ShotOutcome, ValidatedInput, UNSUPPORTED};

    pub async fn uia_snapshot(
        _cap: u32,
        _snapshot_id: &str,
        _window: Option<crate::protocol::WindowSelector>,
    ) -> Result<ImpSnapshot, String> {
        Err(UNSUPPORTED.into())
    }

    pub async fn window_list() -> Result<Vec<crate::protocol::WindowInfo>, String> {
        Err(UNSUPPORTED.into())
    }

    pub async fn window_raise(
        _selector: crate::protocol::WindowSelector,
    ) -> Result<crate::protocol::WindowInfo, String> {
        Err(UNSUPPORTED.into())
    }

    pub fn drop_elements(_id: &str) {}

    pub async fn uia_action(
        _snapshot_id: &str,
        _node: u32,
        _action: &str,
        _value: Option<String>,
    ) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }

    pub async fn send_input(_validated: ValidatedInput) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }

    pub async fn screenshot(_max_width: u32) -> Result<ShotOutcome, String> {
        Err(UNSUPPORTED.into())
    }
}

#[cfg(windows)]
mod imp {
    use super::{ImpSnapshot, ShotOutcome, ValidatedInput};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    use windows::core::BSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
        IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
        IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationTreeWalker,
        IUIAutomationValuePattern, UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
        UIA_LegacyIAccessiblePatternId, UIA_SelectionItemPatternId, UIA_TogglePatternId,
        UIA_ValuePatternId,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEINPUT, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL,
        VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

    /// Recursion guard for pathological trees; hitting it also
    /// marks the snapshot truncated.
    const MAX_DEPTH: u32 = 64;

    /// Live elements of recent snapshots, keyed by snapshot_id,
    /// indexed by node (pre-order) index.
    struct ElementVec(Vec<IUIAutomationElement>);
    // Safety: IUIAutomationElement is a COM interface pointer and
    // the windows crate does not mark it Send/Sync. The Vec is
    // only ever touched under this store's Mutex, and elements
    // are only dereferenced from spawn_blocking threads that
    // initialized COM MTA, the same apartment the snapshot was
    // taken in, so cross-thread use here is sound.
    unsafe impl Send for ElementVec {}
    unsafe impl Sync for ElementVec {}

    static ELEMENTS: OnceLock<Mutex<HashMap<String, Arc<ElementVec>>>> = OnceLock::new();

    fn elements_store() -> &'static Mutex<HashMap<String, Arc<ElementVec>>> {
        ELEMENTS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn store_elements(id: String, elements: Vec<IUIAutomationElement>) {
        if let Ok(mut m) = elements_store().lock() {
            m.insert(id, Arc::new(ElementVec(elements)));
        }
    }

    pub fn drop_elements(id: &str) {
        if let Ok(mut m) = elements_store().lock() {
            m.remove(id);
        }
    }

    fn get_element(id: &str, node: u32) -> Option<IUIAutomationElement> {
        let m = elements_store().lock().ok()?;
        let v = m.get(id)?;
        v.0.get(node as usize).cloned()
    }

    pub async fn uia_snapshot(
        cap: u32,
        snapshot_id: &str,
        window: Option<crate::protocol::WindowSelector>,
    ) -> Result<ImpSnapshot, String> {
        let sid = snapshot_id.to_string();
        tokio::task::spawn_blocking(move || uia_blocking(cap, &sid, window))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    pub async fn window_list() -> Result<Vec<crate::protocol::WindowInfo>, String> {
        tokio::task::spawn_blocking(move || window_list_blocking())
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    pub async fn window_raise(
        selector: crate::protocol::WindowSelector,
    ) -> Result<crate::protocol::WindowInfo, String> {
        tokio::task::spawn_blocking(move || window_raise_blocking(selector))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    pub async fn uia_action(
        snapshot_id: &str,
        node: u32,
        action: &str,
        value: Option<String>,
    ) -> Result<(), String> {
        // TTL/expiry is checked against the cross-platform
        // descriptor store first: an unknown or expired snapshot
        // (or an out-of-range node) errors before any COM work.
        super::snapshot_descriptor_result(snapshot_id, node)?;
        let sid = snapshot_id.to_string();
        let act = action.to_string();
        tokio::task::spawn_blocking(move || uia_action_blocking(&sid, node, &act, value))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    pub async fn send_input(validated: ValidatedInput) -> Result<(), String> {
        tokio::task::spawn_blocking(move || send_input_blocking(validated))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    pub async fn screenshot(max_width: u32) -> Result<ShotOutcome, String> {
        tokio::task::spawn_blocking(move || screenshot_blocking(max_width))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    fn init_com() {
        // UIA is COM. RPC_E_CHANGED_MODE (already initialized with
        // another model) is not fatal for our read-only use.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn uia_blocking(
        cap: u32,
        snapshot_id: &str,
        window: Option<crate::protocol::WindowSelector>,
    ) -> Result<ImpSnapshot, String> {
        init_com();
        let result = unsafe { uia_inner(cap, snapshot_id, window) };
        unsafe { CoUninitialize() };
        result
    }

    // ----- window enumeration / raise (Win32) -----

    fn window_list_blocking() -> Result<Vec<crate::protocol::WindowInfo>, String> {
        unsafe { Ok(enum_windows_inner()) }
    }

    unsafe fn enum_windows_inner() -> Vec<crate::protocol::WindowInfo> {
        use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        };
        struct Ctx {
            windows: Vec<crate::protocol::WindowInfo>,
            foreground: isize,
        }
        unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf);
            let title = if len > 0 {
                String::from_utf16_lossy(&buf[..len as usize])
            } else {
                String::new()
            };
            let visible = IsWindowVisible(hwnd).as_bool();
            let minimized = IsIconic(hwnd).as_bool();
            // Skip windows that are neither visible nor minimized when the title is empty.
            if !visible && !minimized && title.is_empty() {
                return BOOL(1);
            }
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut process = String::new();
            if pid != 0 {
                if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut pbuf = [0u16; 1024];
                    let mut plen = pbuf.len() as u32;
                    if QueryFullProcessImageNameW(
                        handle,
                        PROCESS_NAME_FORMAT(0),
                        windows::core::PWSTR(pbuf.as_mut_ptr()),
                        &mut plen,
                    )
                    .is_ok()
                    {
                        let full = String::from_utf16_lossy(&pbuf[..plen as usize]);
                        process = full
                            .rsplit(|c| c == '\\' || c == '/')
                            .next()
                            .unwrap_or(&full)
                            .to_string();
                    }
                    let _ = windows::Win32::Foundation::CloseHandle(handle);
                }
            }
            ctx.windows.push(crate::protocol::WindowInfo {
                handle: hwnd.0 as i64,
                title,
                process,
                pid,
                rect: [rect.left, rect.top, rect.right, rect.bottom],
                foreground: hwnd.0 as isize == ctx.foreground,
                visible,
                minimized,
            });
            BOOL(1)
        }
        let fg = GetForegroundWindow();
        let mut ctx = Ctx {
            windows: Vec::new(),
            foreground: fg.0 as isize,
        };
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
        ctx.windows
    }

    fn window_raise_blocking(
        selector: crate::protocol::WindowSelector,
    ) -> Result<crate::protocol::WindowInfo, String> {
        unsafe {
            let windows = enum_windows_inner();
            let info = super::match_window_selector(&windows, &selector)?.clone();
            use windows::Win32::Foundation::HWND;
            // Note: SetActiveWindow has no free-function binding
            // in windows 0.58 (checked System::Threading and
            // UI::WindowsAndMessaging; CI E0432 on both), so the
            // raise relies on AttachThreadInput + BringWindowToTop
            // + SetForegroundWindow, verified below.
            use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
            use windows::Win32::UI::WindowsAndMessaging::{
                BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
                SetForegroundWindow, ShowWindow, SW_RESTORE,
            };
            let hwnd = HWND(info.handle as *mut std::ffi::c_void);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let current = GetCurrentThreadId();
            let fg = GetForegroundWindow();
            let fg_thread = if fg.0.is_null() {
                0
            } else {
                GetWindowThreadProcessId(fg, None)
            };
            let target_thread = GetWindowThreadProcessId(hwnd, None);
            let attach_fg = fg_thread != 0 && fg_thread != current;
            let attach_target = target_thread != 0 && target_thread != current && target_thread != fg_thread;
            if attach_fg {
                let _ = AttachThreadInput(current, fg_thread, true);
            }
            if attach_target {
                let _ = AttachThreadInput(current, target_thread, true);
            }
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            if attach_target {
                let _ = AttachThreadInput(current, target_thread, false);
            }
            if attach_fg {
                let _ = AttachThreadInput(current, fg_thread, false);
            }
            let now_fg = GetForegroundWindow();
            super::raise_outcome(info.handle, now_fg.0 as i64)?;
            Ok(info)
        }
    }

    unsafe fn uia_inner(
        cap: u32,
        snapshot_id: &str,
        window: Option<crate::protocol::WindowSelector>,
    ) -> Result<ImpSnapshot, String> {
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("uia automation unavailable: {e}"))?;
        // Targeted snapshot: resolve root from selector via
        // ElementFromHandle (handle, or first window_list match
        // for process/title). No selector = existing
        // foreground-then-desktop-root behavior, unchanged.
        let root = if let Some(sel) = &window {
            let windows = enum_windows_inner();
            let info = super::match_window_selector(&windows, sel)?;
            use windows::Win32::Foundation::HWND;
            let hwnd = HWND(info.handle as *mut std::ffi::c_void);
            Some(
                automation
                    .ElementFromHandle(hwnd)
                    .map_err(|e| format!("uia ElementFromHandle failed: {e}"))?,
            )
        } else {
            foreground_element(&automation).or_else(|| automation.GetRootElement().ok())
        }
        .ok_or("uia: no root element available")?;
        let walker = automation
            .RawViewWalker()
            .map_err(|e| format!("uia walker unavailable: {e}"))?;
        let mut state = WalkState {
            count: 0,
            cap,
            truncated: false,
            elements: Vec::new(),
            descriptors: Vec::new(),
        };
        let tree = walk(&walker, &root, 0, &mut state);
        // Snapshot binding: the cached elements below are the live
        // elements walked from `root`, so they are bound to the
        // window the snapshot was rooted at (targeted or
        // foreground). uia_action on this snapshot_id therefore
        // acts on that window even if foreground changes later.
        store_elements(snapshot_id.to_string(), std::mem::take(&mut state.elements));
        Ok(ImpSnapshot {
            json: tree.to_string(),
            node_count: state.count,
            truncated: state.truncated,
            descriptors: std::mem::take(&mut state.descriptors),
        })
    }

    fn uia_action_blocking(
        snapshot_id: &str,
        node: u32,
        action: &str,
        value: Option<String>,
    ) -> Result<(), String> {
        init_com();
        let result = unsafe { uia_action_inner(snapshot_id, node, action, value) };
        unsafe { CoUninitialize() };
        result
    }

    unsafe fn uia_action_inner(
        snapshot_id: &str,
        node: u32,
        action: &str,
        value: Option<String>,
    ) -> Result<(), String> {
        let el = get_element(snapshot_id, node)
            .ok_or_else(|| "node_not_found".to_string())?;
        let failed = |e: windows::core::Error| format!("uia_action {action} failed: {e}");
        match action {
            "invoke" => {
                if let Ok(p) =
                    el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                {
                    p.Invoke().map_err(failed)
                } else if let Ok(p) = el.GetCurrentPatternAs::<
                    IUIAutomationLegacyIAccessiblePattern,
                >(UIA_LegacyIAccessiblePatternId)
                {
                    p.DoDefaultAction().map_err(failed)
                } else {
                    Err("pattern_unsupported".into())
                }
            }
            "toggle" => {
                let p = el
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .map_err(|_| "pattern_unsupported".to_string())?;
                p.Toggle().map_err(failed)
            }
            "expand" => {
                let p = el
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )
                    .map_err(|_| "pattern_unsupported".to_string())?;
                p.Expand().map_err(failed)
            }
            "collapse" => {
                let p = el
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )
                    .map_err(|_| "pattern_unsupported".to_string())?;
                p.Collapse().map_err(failed)
            }
            "select" => {
                let p = el
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    )
                    .map_err(|_| "pattern_unsupported".to_string())?;
                p.Select().map_err(failed)
            }
            "set_value" => {
                let v = value.ok_or_else(|| "set_value requires a value".to_string())?;
                let p = el
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .map_err(|_| "pattern_unsupported".to_string())?;
                p.SetValue(&BSTR::from(v.as_str())).map_err(failed)
            }
            "focus" => el.SetFocus().map_err(failed),
            other => Err(format!("unknown uia action: {other}")),
        }
    }

    // ----- raw input (SendInput) -----

    fn send_input_blocking(v: ValidatedInput) -> Result<(), String> {
        unsafe {
            match v {
                ValidatedInput::Click { x, y } => {
                    set_cursor(x, y)?;
                    send_inputs(&[
                        mouse_input(MOUSEEVENTF_LEFTDOWN, 0),
                        mouse_input(MOUSEEVENTF_LEFTUP, 0),
                    ])
                }
                ValidatedInput::DoubleClick { x, y } => {
                    set_cursor(x, y)?;
                    send_inputs(&[
                        mouse_input(MOUSEEVENTF_LEFTDOWN, 0),
                        mouse_input(MOUSEEVENTF_LEFTUP, 0),
                        mouse_input(MOUSEEVENTF_LEFTDOWN, 0),
                        mouse_input(MOUSEEVENTF_LEFTUP, 0),
                    ])
                }
                ValidatedInput::RightClick { x, y } => {
                    set_cursor(x, y)?;
                    send_inputs(&[
                        mouse_input(MOUSEEVENTF_RIGHTDOWN, 0),
                        mouse_input(MOUSEEVENTF_RIGHTUP, 0),
                    ])
                }
                ValidatedInput::Type { text } => {
                    let mut inputs = Vec::with_capacity(text.len() * 2);
                    for unit in text.encode_utf16() {
                        inputs.push(key_input(
                            VIRTUAL_KEY(0),
                            unit,
                            KEYEVENTF_UNICODE,
                        ));
                        inputs.push(key_input(
                            VIRTUAL_KEY(0),
                            unit,
                            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        ));
                    }
                    for chunk in inputs.chunks(64) {
                        send_inputs(chunk)?;
                    }
                    Ok(())
                }
                ValidatedInput::Key { parsed } => {
                    let vk = key_vk(&parsed.key)
                        .ok_or_else(|| format!("unknown key: {}", parsed.key))?;
                    let mut mods: Vec<VIRTUAL_KEY> = Vec::new();
                    if parsed.ctrl {
                        mods.push(VK_CONTROL);
                    }
                    if parsed.alt {
                        mods.push(VK_MENU);
                    }
                    if parsed.shift {
                        mods.push(VK_SHIFT);
                    }
                    if parsed.win {
                        mods.push(VK_LWIN);
                    }
                    let mut inputs = Vec::new();
                    for m in &mods {
                        inputs.push(key_input(*m, 0, KEYBD_EVENT_FLAGS(0)));
                    }
                    inputs.push(key_input(VIRTUAL_KEY(vk), 0, KEYBD_EVENT_FLAGS(0)));
                    inputs.push(key_input(VIRTUAL_KEY(vk), 0, KEYEVENTF_KEYUP));
                    for m in mods.iter().rev() {
                        inputs.push(key_input(*m, 0, KEYEVENTF_KEYUP));
                    }
                    send_inputs(&inputs)
                }
                ValidatedInput::Scroll { x, y, delta } => {
                    set_cursor(x, y)?;
                    send_inputs(&[mouse_input(MOUSEEVENTF_WHEEL, delta as u32)])
                }
            }
        }
    }

    unsafe fn set_cursor(x: i32, y: i32) -> Result<(), String> {
        SetCursorPos(x, y).map_err(|e| format!("input SetCursorPos failed: {e}"))
    }

    unsafe fn send_inputs(inputs: &[INPUT]) -> Result<(), String> {
        let sent = SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(format!(
                "input SendInput sent {sent} of {} events",
                inputs.len()
            ))
        }
    }

    fn mouse_input(flags: MOUSE_EVENT_FLAGS, data: u32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn key_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// Virtual-key code for an allowlisted key name (the parser
    /// already validated it; None is unreachable in practice).
    fn key_vk(key: &str) -> Option<u16> {
        let b = key.as_bytes();
        if b.len() == 1 {
            let c = b[0];
            if c.is_ascii_lowercase() {
                return Some(c.to_ascii_uppercase() as u16);
            }
            if c.is_ascii_digit() {
                return Some(c as u16);
            }
            return None;
        }
        match key {
            "enter" => Some(0x0D),
            "tab" => Some(0x09),
            "esc" => Some(0x1B),
            "space" => Some(0x20),
            "backspace" => Some(0x08),
            "delete" => Some(0x2E),
            "home" => Some(0x24),
            "end" => Some(0x23),
            "pageup" => Some(0x21),
            "pagedown" => Some(0x22),
            "up" => Some(0x26),
            "down" => Some(0x28),
            "left" => Some(0x25),
            "right" => Some(0x27),
            _ => {
                if let Some(rest) = key.strip_prefix('f') {
                    if let Ok(n) = rest.parse::<u16>() {
                        if (1..=12).contains(&n) {
                            return Some(0x70 + (n - 1));
                        }
                    }
                }
                None
            }
        }
    }

    unsafe fn foreground_element(automation: &IUIAutomation) -> Option<IUIAutomationElement> {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        automation.ElementFromHandle(hwnd).ok()
    }

    struct WalkState {
        count: u32,
        cap: u32,
        truncated: bool,
        elements: Vec<IUIAutomationElement>,
        descriptors: Vec<super::NodeDescriptor>,
    }

    unsafe fn walk(
        walker: &IUIAutomationTreeWalker,
        el: &IUIAutomationElement,
        depth: u32,
        state: &mut WalkState,
    ) -> Value {
        state.count += 1;
        // Node index definition: the pre-order traversal position
        // (0-based, root = 0), i.e. count-1 at visit time.
        // Elements and descriptors are pushed here, in exactly
        // the order nodes are visited, so vec index i is tree
        // node i for both the element store and the descriptor
        // store.
        let name = el
            .CurrentName()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let control_type =
            control_type_name(el.CurrentControlType().map(|t| t.0).unwrap_or(0));
        state.elements.push(el.clone());
        state.descriptors.push(super::NodeDescriptor {
            name: name.clone(),
            control_type: control_type.clone(),
        });
        let rect = el.CurrentBoundingRectangle().unwrap_or_default();
        let mut node = json!({
            "name": name,
            "control_type": control_type,
            "automation_id": el
                .CurrentAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            "class_name": el
                .CurrentClassName()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            "rect": [
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top
            ],
            "enabled": el.CurrentIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
            "offscreen": el
                .CurrentIsOffscreen()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            "children": [],
        });
        let mut children = Vec::new();
        if depth < MAX_DEPTH {
            let mut next = walker.GetFirstChildElement(el).ok();
            while let Some(child) = next {
                if state.count >= state.cap {
                    state.truncated = true;
                    break;
                }
                children.push(walk(walker, &child, depth + 1, state));
                next = walker.GetNextSiblingElement(&child).ok();
            }
        } else if walker.GetFirstChildElement(el).is_ok() {
            state.truncated = true;
        }
        node["children"] = Value::Array(children);
        node
    }

    /// UIA control type ids (Win32 UIA_ControlTypePropertyId
    /// values) to their stable names.
    fn control_type_name(id: i32) -> String {
        match id {
            50000 => "Button".into(),
            50001 => "Calendar".into(),
            50002 => "CheckBox".into(),
            50003 => "ComboBox".into(),
            50004 => "Edit".into(),
            50005 => "Hyperlink".into(),
            50006 => "Image".into(),
            50007 => "ListItem".into(),
            50008 => "List".into(),
            50009 => "Menu".into(),
            50010 => "MenuBar".into(),
            50011 => "MenuItem".into(),
            50012 => "ProgressBar".into(),
            50013 => "RadioButton".into(),
            50014 => "ScrollBar".into(),
            50015 => "Slider".into(),
            50016 => "Spinner".into(),
            50017 => "StatusBar".into(),
            50018 => "Tab".into(),
            50019 => "TabItem".into(),
            50020 => "Text".into(),
            50021 => "ToolBar".into(),
            50022 => "ToolTip".into(),
            50023 => "Tree".into(),
            50024 => "TreeItem".into(),
            50025 => "Custom".into(),
            50026 => "Group".into(),
            50027 => "Thumb".into(),
            50028 => "DataGrid".into(),
            50029 => "DataItem".into(),
            50030 => "Document".into(),
            50031 => "SplitButton".into(),
            50032 => "Window".into(),
            50033 => "Pane".into(),
            50034 => "Header".into(),
            50035 => "HeaderItem".into(),
            50036 => "Table".into(),
            50037 => "TitleBar".into(),
            50038 => "Separator".into(),
            50039 => "SemanticZoom".into(),
            50040 => "AppBar".into(),
            other => format!("Unknown({other})"),
        }
    }

    fn screenshot_blocking(max_width: u32) -> Result<ShotOutcome, String> {
        init_com();
        let result = unsafe { gdi_capture(max_width) };
        unsafe { CoUninitialize() };
        result
    }

    unsafe fn gdi_capture(max_width: u32) -> Result<ShotOutcome, String> {
        use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };

        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if w <= 0 || h <= 0 {
            return Err("screenshot: virtual screen size unavailable".into());
        }
        let screen_dc = GetDC(None);
        if screen_dc.0.is_null() {
            return Err("screenshot: GetDC failed".into());
        }
        let shot = gdi_capture_with_dc(screen_dc, x, y, w, h, max_width);
        let _ = ReleaseDC(None, screen_dc);
        shot
    }

    unsafe fn gdi_capture_with_dc(
        screen_dc: windows::Win32::Graphics::Gdi::HDC,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        max_width: u32,
    ) -> Result<ShotOutcome, String> {
        use image::ImageEncoder as _;
        use std::ffi::c_void;
        use windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
            GetDIBits, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
            HGDIOBJ, SRCCOPY,
        };

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.0.is_null() {
            return Err("screenshot: CreateCompatibleDC failed".into());
        }
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        if bmp.0.is_null() {
            let _ = DeleteDC(mem_dc);
            return Err("screenshot: CreateCompatibleBitmap failed".into());
        }
        let old = SelectObject(mem_dc, HGDIOBJ(bmp.0));
        let blit = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY);
        let _ = SelectObject(mem_dc, old);
        if blit.is_err() {
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem_dc);
            return Err("screenshot: BitBlt failed".into());
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative height: top-down row order.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        if lines == 0 {
            return Err("screenshot: GetDIBits failed".into());
        }
        // GDI hands back BGRA; the image crate wants RGBA.
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let img = image::RgbaImage::from_raw(w as u32, h as u32, buf)
            .ok_or("screenshot: pixel buffer size mismatch")?;
        let img = if w as u32 > max_width {
            let nh = ((h as u64) * (max_width as u64) / (w as u64)).max(1) as u32;
            image::imageops::resize(
                &img,
                max_width,
                nh,
                image::imageops::FilterType::Triangle,
            )
        } else {
            img
        };
        let mut png: Vec<u8> = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder
            .write_image(
                &img,
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| format!("screenshot: png encode failed: {e}"))?;
        Ok(ShotOutcome {
            png,
            width: img.width(),
            height: img.height(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: &str) -> InputRequest {
        InputRequest {
            kind: kind.into(),
            x: None,
            y: None,
            text: None,
            keys: None,
            delta: None,
        }
    }

    #[test]
    fn key_combo_valid() {
        let k = parse_key_combo("ctrl+l").unwrap();
        assert!(k.ctrl && !k.alt && !k.shift && !k.win);
        assert_eq!(k.key, "l");
        let k = parse_key_combo("ctrl+shift+esc").unwrap();
        assert!(k.ctrl && k.shift);
        assert_eq!(k.key, "esc");
        let k = parse_key_combo("a").unwrap();
        assert_eq!(k.key, "a");
        assert!(!k.ctrl && !k.alt && !k.shift && !k.win);
        let k = parse_key_combo("f5").unwrap();
        assert_eq!(k.key, "f5");
        let k = parse_key_combo("win+r").unwrap();
        assert!(k.win);
        assert_eq!(k.key, "r");
        let k = parse_key_combo("Ctrl+L").unwrap();
        assert!(k.ctrl);
        assert_eq!(k.key, "l");
    }

    #[test]
    fn key_combo_rejected() {
        assert!(parse_key_combo("ctrl").is_err(), "modifier-only");
        assert!(parse_key_combo("ctrl+alt").is_err(), "modifier-only");
        assert!(parse_key_combo("ctrl+banana").is_err(), "unknown key");
        assert!(parse_key_combo("ctrl+l+k").is_err(), "two keys");
        assert!(parse_key_combo("").is_err(), "empty");
        assert!(parse_key_combo("ctrl+ctrl+l").is_err(), "duplicate modifier");
        assert!(parse_key_combo("f13").is_err(), "f13 out of range");
    }

    #[test]
    fn type_cap_and_input_validation() {
        let mut r = req("type");
        r.text = Some("x".repeat(MAX_TYPE_CHARS));
        assert!(validate_input(&r).is_ok(), "4096 chars ok");
        r.text = Some("x".repeat(MAX_TYPE_CHARS + 1));
        let e = validate_input(&r).unwrap_err();
        assert!(e.contains("4096"), "cap error mentions the cap: {e}");

        let mut r = req("click");
        r.x = Some(10);
        assert!(validate_input(&r).is_err(), "click missing y");
        r.y = Some(20);
        assert!(matches!(
            validate_input(&r).unwrap(),
            ValidatedInput::Click { x: 10, y: 20 }
        ));

        let mut r = req("scroll");
        r.x = Some(1);
        r.y = Some(2);
        r.delta = Some(-120);
        assert!(matches!(
            validate_input(&r).unwrap(),
            ValidatedInput::Scroll { x: 1, y: 2, delta: -120 }
        ));

        assert!(validate_input(&req("explode")).is_err(), "unknown kind");

        let mut r = req("key");
        r.keys = Some("ctrl+banana".into());
        assert!(validate_input(&r).is_err(), "bad combo rejected at validation");
    }

    fn descriptors(n: usize) -> Vec<NodeDescriptor> {
        (0..n)
            .map(|i| NodeDescriptor {
                name: format!("node{i}"),
                control_type: "Button".into(),
            })
            .collect()
    }

    #[test]
    fn snapshot_store_eviction_ttl_and_nodes() {
        // LRU eviction beyond MAX_SNAPSHOTS.
        let mut store = SnapshotStore::new();
        for i in 0..=MAX_SNAPSHOTS {
            let evicted = store.insert(format!("snap{i}"), descriptors(2), (i as u128) * 10);
            if i < MAX_SNAPSHOTS {
                assert!(evicted.is_empty(), "no eviction at {i}");
            } else {
                assert_eq!(evicted, vec!["snap0".to_string()], "oldest evicted");
            }
        }
        assert_eq!(
            store.descriptor("snap0", 0, 1000).unwrap_err(),
            "snapshot_expired"
        );

        // TTL: inserted at t=0, dead at t=TTL+1.
        let mut store = SnapshotStore::new();
        store.insert("s".into(), descriptors(2), 0);
        assert!(store.descriptor("s", 0, SNAPSHOT_TTL_MS).is_ok());
        assert_eq!(
            store.descriptor("s", 0, SNAPSHOT_TTL_MS + 1).unwrap_err(),
            "snapshot_expired"
        );

        // Node out of range on a live snapshot.
        let mut store = SnapshotStore::new();
        store.insert("s".into(), descriptors(2), 0);
        assert_eq!(store.descriptor("s", 5, 10).unwrap_err(), "node_not_found");
        assert_eq!(store.descriptor("s", 1, 10).unwrap().name, "node1");

        // LRU: a descriptor hit refreshes last_used, so the
        // touched snapshot survives the next eviction round.
        let mut store = SnapshotStore::new();
        for i in 0..MAX_SNAPSHOTS {
            store.insert(format!("s{i}"), descriptors(1), (i as u128) * 10);
        }
        store.descriptor("s0", 0, 10_000).unwrap();
        let evicted = store.insert("new".into(), descriptors(1), 10_010);
        assert_eq!(evicted, vec!["s1".to_string()], "s0 refreshed, s1 is LRU");
        assert!(store.descriptor("s0", 0, 10_020).is_ok());

        // insert prunes expired ids and reports them as evicted;
        // an explicit prune afterwards has nothing left to drop.
        let mut store = SnapshotStore::new();
        store.insert("old".into(), descriptors(1), 0);
        let evicted = store.insert("fresh".into(), descriptors(1), SNAPSHOT_TTL_MS + 1);
        assert_eq!(evicted, vec!["old".to_string()]);
        assert!(store.prune(SNAPSHOT_TTL_MS + 1).is_empty());
    }

    use crate::protocol::BatchStep;

    fn waits(n: usize) -> Vec<BatchStep> {
        (0..n).map(|_| BatchStep::Wait { ms: 1 }).collect()
    }

    #[test]
    fn batch_caps_and_step_validation() {
        assert!(validate_batch(&waits(MAX_BATCH_STEPS)).is_ok(), "50 steps ok");
        let e = validate_batch(&waits(MAX_BATCH_STEPS + 1)).unwrap_err();
        assert!(e.contains("50"), "cap error names the cap: {e}");
        assert!(validate_batch(&[]).is_err(), "empty batch rejected");
        assert!(
            validate_batch(&[BatchStep::Wait { ms: MAX_WAIT_MS }]).is_ok(),
            "wait at cap ok"
        );
        assert!(
            validate_batch(&[BatchStep::Wait { ms: MAX_WAIT_MS + 1 }]).is_err(),
            "wait over cap rejected"
        );
        assert!(
            validate_batch(&[BatchStep::Type {
                text: "x".repeat(MAX_TYPE_CHARS + 1)
            }])
            .is_err(),
            "over-cap type step rejected"
        );
        assert!(
            validate_batch(&[BatchStep::Key {
                keys: "ctrl+banana".into()
            }])
            .is_err(),
            "bad key step rejected"
        );
        assert!(
            validate_batch(&[BatchStep::UiaAction {
                snapshot_id: "s".into(),
                node: 0,
                action: "set_value".into(),
                value: None,
            }])
            .is_err(),
            "set_value without value rejected"
        );
        assert!(
            validate_batch(&[BatchStep::UiaAction {
                snapshot_id: "s".into(),
                node: 0,
                action: "explode".into(),
                value: None,
            }])
            .is_err(),
            "unknown uia action rejected"
        );
    }

    fn win(handle: i64, title: &str, process: &str) -> crate::protocol::WindowInfo {
        crate::protocol::WindowInfo {
            handle,
            title: title.into(),
            process: process.into(),
            pid: 1,
            rect: [0, 0, 100, 100],
            foreground: false,
            visible: true,
            minimized: false,
        }
    }

    #[test]
    fn selector_matching() {
        use crate::protocol::WindowSelector;
        let wins = vec![
            win(10, "Notepad - hello.txt", "notepad.exe"),
            win(20, "Google Chrome", "chrome.exe"),
        ];
        // handle wins even if process/title would match another
        let sel = WindowSelector {
            handle: Some(20),
            process: Some("notepad.exe".into()),
            title_contains: Some("Notepad".into()),
        };
        assert_eq!(match_window_selector(&wins, &sel).unwrap().handle, 20);
        // process case-insensitive exact
        let sel = WindowSelector { handle: None, process: Some("NOTEPAD.EXE".into()), title_contains: None };
        assert_eq!(match_window_selector(&wins, &sel).unwrap().handle, 10);
        // process exact, not substring
        let sel = WindowSelector { handle: None, process: Some("note".into()), title_contains: None };
        assert_eq!(match_window_selector(&wins, &sel).unwrap_err(), "window_not_found");
        // title case-insensitive contains
        let sel = WindowSelector { handle: None, process: None, title_contains: Some("chrome".into()) };
        assert_eq!(match_window_selector(&wins, &sel).unwrap().handle, 20);
        // no match
        let sel = WindowSelector { handle: None, process: None, title_contains: Some("NoSuch".into()) };
        assert_eq!(match_window_selector(&wins, &sel).unwrap_err(), "window_not_found");
        let sel = WindowSelector::default();
        assert_eq!(match_window_selector(&wins, &sel).unwrap_err(), "window_not_found");
    }

    #[test]
    fn raise_outcome_decision() {
        assert!(raise_outcome(42, 42).is_ok());
        let e = raise_outcome(42, 7).unwrap_err();
        assert!(e.starts_with("raise_refused"), "{e}");
        assert!(raise_outcome(42, 0).is_err());
    }

    #[test]
    fn batch_digest_shape_and_no_text_leak() {
        let resolve = |_: &str, _: u32| Some(("Save".to_string(), "Button".to_string()));
        let steps = vec![
            BatchStep::Click { x: 1, y: 2 },
            BatchStep::Type {
                text: "SECRET-TEXT-123".into(),
            },
            BatchStep::Key { keys: "enter".into() },
            BatchStep::Wait { ms: 500 },
            BatchStep::UiaAction {
                snapshot_id: "snap1".into(),
                node: 3,
                action: "invoke".into(),
                value: None,
            },
        ];
        let d = batch_digest(&steps, &resolve);
        assert!(d.contains("click"), "digest: {d}");
        assert!(d.contains("type(15 chars)"), "digest: {d}");
        assert!(d.contains("key enter"), "digest: {d}");
        assert!(d.contains("wait 500ms"), "digest: {d}");
        assert!(d.contains("uia invoke 'Save'"), "digest: {d}");
        assert!(!d.contains("SECRET-TEXT-123"), "digest leaks text: {d}");

        // Unresolved snapshot falls back to the node number.
        let none = |_: &str, _: u32| None;
        let d2 = batch_digest(&steps, &none);
        assert!(d2.contains("uia invoke node 3"), "digest: {d2}");
        assert!(!d2.contains("SECRET-TEXT-123"), "digest leaks text: {d2}");
    }
}
