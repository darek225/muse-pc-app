# SPEC: Window management for the Muse PC link (2026-11-19)

## Why

Found live 2026-11-19 during the anywhere proofs. The link has no window
management at all:

- `uia_snapshot` roots at whatever window happens to be foreground.
  Snapshotting or acting on a background window is impossible.
- Raising a window is done by shelling out to WScript `AppActivate`
  through exec. It is unreliable: `AppActivate('Notepad')` reported
  success while the window never came forward (worked around by
  minimizing Chrome instead), and `AppActivate('Chrome')` returned
  False and failed to restore a minimized Chrome.

The user directive: the agent should be able to work in the background,
targeting windows directly, not fight over the foreground.

## Scope

All under the existing `gui` capability tier and audit rules.

1. **window_list**: enumerate top-level windows: title, process name,
   window handle (stable id for the session), rect, state
   (foreground / visible / minimized). No content, metadata only.
2. **Targeted snapshot**: `uia_snapshot` gains an optional window
   selector (handle from window_list, or process/title match). A
   snapshot of a background window must work while another window is
   foreground. Existing no-target behavior (foreground window) is
   unchanged.
3. **window_raise**: bring a target window to the foreground and
   restore it if minimized, using a method that works from a
   background process under Windows foreground rules (e.g.
   AttachThreadInput + SetForegroundWindow + ShowWindow, or the
   UI Automation WindowPattern where applicable). Success is defined
   as: a subsequent window_list reports the target as foreground.
   If Windows still refuses, return a distinct error
   (`raise_refused`) instead of silent success.
4. **Targeted uia_action**: actions accept the same window selector
   via the snapshot they reference (snapshots already bind to the
   window they were taken from; verify and document this binding).

Out of scope: virtual desktops, multi-monitor placement, moving or
resizing windows beyond restore.

## Success criteria

1. New test suite for window ops passes: list shows a known test
   window; snapshot of a background window returns its tree while a
   different window is foreground; raise restores a minimized window
   and window_list then reports it foreground.
2. All existing suites stay green: Phase 3 PASS=30, input PASS=13,
   jobs PASS=4, CF PASS=14, W1 PASS=5, link-core unit tests pass.
3. Windows CI SUCCESS on the branch tip.
4. Audit lines for window_list / window_raise carry descriptors only
   (title + process), consistent with existing GUI audit rules.
5. Evidence file maps every criterion to gate output, file/line level
   for the raise implementation and the snapshot rooting change.
