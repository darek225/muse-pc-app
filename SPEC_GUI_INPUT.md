# SPEC: GUI input ("hands") for Muse PC

Authorized by Darek 2026-11-18 ("I want you to have hands too").
Phase 3 gave the link eyes (uia_snapshot + screenshot, gui tier).
This slice adds actuation on the same rails: same Capability::Gui
tier (default Ask), same approvals, same audit, same signing.

## Objective
Two new signed request types, end to end (protocol, device, CLI,
relay pass-through lists, test suite):

1. `uia_action` — act on an element from a prior snapshot.
   - `uia_snapshot` responses gain a `snapshot_id`. The device keeps
     a cache: snapshot_id -> the live IUIAutomationElement for each
     node index in the returned tree. TTL 120s, max 8 snapshots,
     evicted LRU. Cache is device-memory only.
   - Request: {snapshot_id, node (index in that snapshot's tree),
     action, value?}. Actions: `invoke`, `toggle`, `expand`,
     `collapse`, `select`, `set_value` (requires value), `focus`.
     Map to UIA patterns (Invoke, Toggle, ExpandCollapse,
     SelectionItem, Value, SetFocus fallback). If the element lacks
     the pattern, fall back ONLY where safe: invoke -> legacy
     accessible default action if available, else error
     `pattern_unsupported`. Never synthesize raw clicks as a silent
     fallback inside uia_action (that is what `input` is for).
   - Stale snapshot_id or node -> error `snapshot_expired` /
     `node_not_found`, so the client re-snapshots.
2. `input` — raw input injection via SendInput (windows crate,
   KeyboardAndMouse), for apps with no accessibility surface.
   - {kind: "click"|"double_click"|"right_click", x, y}
   - {kind: "type", text} — Unicode via KEYEVENTF_UNICODE, cap
     4096 chars, error above.
   - {kind: "key", keys: "ctrl+l"} — modifiers ctrl/alt/shift/win +
     one named key from an allowlist (a-z, 0-9, enter, tab, esc,
     space, backspace, delete, home, end, pageup, pagedown, arrows,
     f1-f12). Unknown key -> error, nothing sent.
   - {kind: "scroll", x, y, delta}
   Coordinates are absolute screen pixels (same space as screenshot
   PNG dimensions and snapshot rects).

## Rails (no new machinery)
- Both types: Capability::Gui, tier default Ask; approval detail
  strings must say what will happen in plain terms: for uia_action
  the element name + control_type + action; for input the kind +
  coords, or for type the char count (NEVER the text itself).
- Audit: log action kind + target descriptor (element name/type or
  coords/key combo). For `type`, log char count only, never content.
- Paused state and kill switch block both, like every capability.
- Relay: add both types to is_request() in BOTH relays (Rust dev
  relay and cloud-relay/src/index.ts request list) so offline
  queueing treats them as requests. (They queue like any request;
  note in evidence if you judge queueing a stale click dangerous —
  flag it, do not silently change semantics.)
- Windows implementation in link-core/src/gui.rs next to Phase 3,
  spawn_blocking + COM init, `windows` 0.58 target-gated as today.
  Non-Windows builds return the same platform error Phase 3 uses.

## CLI
- `muse-link uia-act <snapshot_id> <node> <action> [value]`
- `muse-link input click <x> <y>` / `input type <text>` /
  `input key <combo>` / `input scroll <x> <y> <delta>`
- `muse-link uia` output prints the snapshot_id so the flow is
  snapshot -> read id -> act.

## Success criteria (evidence required)
- I1: Protocol suite extended (the phase3-assets harness pattern):
  both new types route, require the gui tier (approval hold +
  approve_once + deny paths), respect paused state, and on Linux
  return the platform error AFTER approval (proving the full path).
  Suite total reported as PASS=n FAIL=0.
- I2: Windows CI on the branch green (compiles the real UIA pattern
  code + SendInput paths).
- I3: Offline Rust workspace build exit 0 (desktop-excluded scratch
  copy, as before); existing suites unregressed (run the Phase 3
  suite script: still PASS=30 or its current count, 0 fails).
- I4: Unit tests for the pure parts: key-combo parser (valid combos,
  unknown key rejected, modifier-only rejected), type-length cap,
  snapshot cache eviction/TTL logic (inject a clock or keep it
  trivially testable).
- I5: On-PC proof is OUT of this build's gate (PC unreachable at
  spec time). It is defined here so it can run the moment the PC is
  back: exec-open Notepad, uia snapshot, uia_action set_value (or
  input type) a known string, screenshot shows the string, audit
  lines present with no typed content. Parent runs it post-merge.

## Out of scope
- Drag paths, multi-touch, drawing/stylus pressure.
- Recording/macros, coordinate-relative-to-window addressing.
- Any change to tier defaults.

## Execution limits
- Branch `agent/20261118-gui-input`, fresh worktree, lock file with
  heartbeat <=15 min, terminal awaiting-merge / failed only,
  coordinator never merges, `git add` explicit paths only.
- Copy app/.cargo/config.toml (rsproxy) into the worktree before
  cargo. Reuse durable suite assets from
  ~/workspace/.tmp-build/phase3-assets/ and save new assets there
  too (never /tmp only).
- Evidence: INPUT_EVIDENCE.md at branch repo root, per-criterion
  PASS/FAIL with command output excerpts and test counts.
