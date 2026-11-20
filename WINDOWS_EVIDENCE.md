# WINDOWS_EVIDENCE: window management slice (2026-11-19)

Branch: agent/20261119-window-mgmt, base master 59b6db4
Implementation commit: 449d7a9, plus CI fix commits ad9f38d and
20de949. Final tip: 20de94972f93d7262b352e9e6cddffb3fd901488

## Implementation map

- Protocol: `app/crates/link-core/src/protocol.rs`
  - WindowInfo struct line 368, WindowSelector struct line 380
  - Msg::WindowList / WindowListResult / WindowRaise / WindowRaised near line 262
  - Msg::UiaSnapshot gains `window: Option<WindowSelector>` with serde default
- GUI cross-platform + pure helpers: `app/crates/link-core/src/gui.rs`
  - match_window_selector (handle wins, else process case-insensitive exact,
    else title case-insensitive contains; no match -> "window_not_found")
  - raise_outcome (verified foreground -> Ok, else "raise_refused: ...")
  - Unit tests: selector_matching, raise_outcome_decision
- Windows imp: `app/crates/link-core/src/gui.rs` #[cfg(windows)] mod imp
  - enum_windows_inner line 859: EnumWindows, GetWindowTextW, GetWindowRect,
    IsWindowVisible, IsIconic, GetForegroundWindow comparison,
    GetWindowThreadProcessId + OpenProcess + QueryFullProcessImageNameW
    (file-name component only). Skip rule (neither visible nor minimized
    and empty title) commented at the callback.
  - window_raise_blocking line 936: ShowWindow(SW_RESTORE) if IsIconic;
    AttachThreadInput dance lines 968-979 (attach to foreground thread
    and target thread, BringWindowToTop + SetForegroundWindow, detach;
    AttachThreadInput is in Win32::System::Threading in windows 0.58
    with bool args); verification line 982:
    raise_outcome(info.handle, GetForegroundWindow()) - success is
    never reported unverified, failure is Err("raise_refused: ...").
  - Deviation: SetActiveWindow was dropped. It has no free-function
    binding in windows 0.58 at either UI::WindowsAndMessaging or
    System::Threading (CI E0432 on both, runs below). The raise
    sequence is AttachThreadInput + BringWindowToTop +
    SetForegroundWindow, verified against GetForegroundWindow.
  - Targeted snapshot rooting: uia_inner lines 995-1006 resolve the
    root via IUIAutomation::ElementFromHandle for a handle, or the
    first window_list match for process/title; no selector keeps the
    existing foreground-then-desktop-root behavior.
  - Snapshot binding comment lines 1023-1027 at the store_elements
    site: cached elements are the live elements walked from the
    rooted window, so uia_action on that snapshot_id acts on that
    window even if foreground changes later (spec scope item 4).
- Device: `app/crates/link-core/src/device.rs`
  - Dispatch arms lines 821-833; window_list_task line 1258,
    window_raise_task line 1288, both gate_approval(Capability::Gui)
  - Approval/audit details are descriptors only: "window_list" and
    window_raise "<title>" (<process>) (selector-derived before the
    gate; full title/process in the audit record after a successful
    raise). No window content is audited.
  - is_request_msg line 1690, request_id_of line 1713, msg_type line 1768
- Relays: "window_list"/"window_raise" added to is_request in
  app/crates/relay/src/main.rs and REQUEST_TYPES in
  cloud-relay/src/index.ts (no test mirror of the list exists in
  cloud-relay/tests).
- CLI: `app/crates/cli/src/main.rs` - `windows`, `window-raise <selector>`,
  `uia [--max-nodes N] [--window <selector>]`; selector = bare handle,
  proc:<name>, or title:<substr>; USAGE updated.

## Gates (exact outputs)

Scratch build (commands):
  cp -r worktree app -> ~/workspace/.tmp-build/windows-copy;
  copy ~/workspace/muse-pc-app/app/.cargo/config.toml into it;
  remove "crates/desktop" from workspace members;
  TMPDIR=/home/hatch/workspace/.tmp-build cargo build --offline
  Result: exit 0 ("Finished dev profile"), BIN=~/workspace/.tmp-build/windows-copy/target/debug

- cargo test -p link-core (scratch copy): 13 passed, 0 failed
  (includes new selector_matching and raise_outcome_decision tests)
- Phase 3 (run_tests_phase3_wss.sh, BIN env variant; diff vs
  run_tests_phase3.sh confirmed: only the BIN line differs):
  SUMMARY PASS=30 FAIL=0
- run_tests_input.sh: SUMMARY PASS=13 FAIL=0
- run_tests_jobs.sh: SUMMARY PASS=4 FAIL=0
- run_tests_wss.sh (production relay, script's own env conventions):
  SUMMARY PASS=5 FAIL=0
- CF suite (cloud-relay, npm test): PASS=19 FAIL=0
- NEW run_tests_windows.sh (~/workspace/.tmp-build/phase3-assets/,
  modeled on run_tests_phase3.sh): SUMMARY PASS=6 FAIL=0
  WIN1 windows gui=allow -> clean platform error, no panic
  WIN2 window_list gui=ask holds for approval; platform error only
       after approval (audit approval_approved line 8 < gui_error line 9)
  WIN3 window-raise title:NoSuchWindowXYZ -> clean error, no panic
  WIN4 uia --window title:NoSuchWindowXYZ -> parses, clean error
  WIN5 audit contains window_list/window_raise lines, no content blobs
  WIN6 --help lists windows and window-raise
- Windows CI (build-windows, workflow_dispatch):
  run 44671174054 conclusion=success,
  headSha=20de94972f93d7262b352e9e6cddffb3fd901488 (= pushed tip).
  Earlier runs 44669639639 and 44670266170 failed with E0432 on the
  AttachThreadInput/SetActiveWindow imports; fixes ad9f38d, 20de949.

## Spec criteria mapping

1. New test suite for window ops passes: PARTIAL on Linux - the new
   run_tests_windows.sh passes 6/6 for the observable Linux contract
   (protocol, gating, audit, errors, help) and link-core unit tests
   cover selector matching + raise-outcome decision. The live
   Windows parts (list shows a known test window; background
   snapshot while another window is foreground; raise restores a
   minimized window and window_list then reports it foreground)
   are NOT claimed here - see NOT-CLAIMED.
2. Existing suites green: Phase 3 PASS=30, input PASS=13, jobs
   PASS=4, WSS PASS=5, link-core 13 passed. CF is PASS=19 (spec
   text says 14, written before the restart tests; 19 is the
   current master baseline and the no-regression bar).
3. Windows CI SUCCESS on branch tip: run 44671174054,
   conclusion=success, headSha=20de94972f93d7262b352e9e6cddffb3fd901488.
4. Audit lines carry descriptors only: window_list_task /
   window_raise_task in device.rs; WIN5 verifies audit contains
   the descriptor lines and no content blobs; Phase 3 P4/E6 leak
   checks also pass.
5. This evidence file maps every criterion to gate output with
   file/line references for the raise implementation (gui.rs
   936-982) and the snapshot rooting change (gui.rs 995-1006,
   binding comment 1023-1027).

## NOT-CLAIMED

- Real Windows behavior is NOT verified by these gates: a
  background snapshot of a live window, and raising a minimized
  window to verified foreground on a real PC, are verified by the
  parent on the PC after merge+install.
- Linux gates cover protocol, gating, audit, and error paths only.
- Windows CI covers compilation (full workspace + installer
  bundle) only; it does not run the window ops live.
- This evidence commit is docs-only and lands after the CI-verified
  tip 20de949; no code changed after that CI run.
