# Input Evidence — SPEC_GUI_INPUT.md (branch agent/20261118-gui-input)

Coordinator-verified 2026-11-18/19. Base master e614024. Commits:
52d3429 (spec), cdb4b46 (protocol), a45057e (gui), 71316f0
(device), 5fa64b3 (cli + relays), 3dea27d (input_batch amendment).

Process note: the dispatched worker landed the original-scope
commits (through 5fa64b3) and a green CI run, then ended without a
final report. The coordinator recovered per protocol: verified the
commits in the worktree, discarded an uncommitted ~5000-line
Cargo.lock regeneration (the branch lock stays identical to
master's; cargo refreshes it locally, as it does on master),
implemented the input_batch amendment directly, and re-ran every
gate below itself.

## I1 — Protocol suite extended: PASS

Suite: ~/workspace/.tmp-build/phase3-assets/run_tests_input.sh
(coordinator run, log input-suite.log in the same dir):

```
PASS: T1  uia-act approve_once -> platform error AFTER approval;
          audit approval_approved(gui) precedes gui_error kind=uia_action
PASS: T2  uia-act deny -> "approval denied", no new gui_error
PASS: T3  input click approve_once -> platform error;
          approval detail "input click at (10, 20)"
PASS: T4  input type secrecy: detail "input type 23 chars",
          secret string absent from all agent data (leak: 0)
PASS: T5  input key ctrl+l approve_once -> platform error;
          detail "input key ctrl+l"
PASS: T6  paused -> "refused: link is paused", no approval raised
PASS: T7  gui=allow: input + uia-act run with zero approval holds
PASS: T9  input queued while device offline flushes on reconnect
PASS: T8  gui=never: both types refused "Gui is set to Never",
          zero gui_error lines
================ SUMMARY: PASS=13 FAIL=0 ================
```
(T9 runs before T8 in the script; batch tests B1-B4 are counted
under I6. A first coordinator run scored 0/13 because the scratch
build nested the app dir one level deep and BIN pointed at a
nonexistent path — harness setup error, fixed by pointing BIN at
the real target dir; the re-run above is the valid one.)

## I2 — Windows CI: PASS

Run 44453470673 (workflow_dispatch on the branch tip 3dea27d,
which includes the batch commit): SUCCESS (gh run watch
--exit-status -> 0). This compiles the real Windows UIA pattern
code (Invoke/Toggle/ExpandCollapse/SelectionItem/Value/
LegacyIAccessible/SetFocus) and the SendInput paths. An earlier
run, 44449840269 on 5fa64b3 (pre-batch), was also SUCCESS.

## I3 — Offline build + Phase 3 regression: PASS

- Desktop-excluded scratch copy of the final tree
  (~/workspace/.tmp-build/input-copy/app, members = link-core,
  relay, agent, cli): `cargo build --offline` exit 0
  ("Finished dev profile in 2m 33s").
- Phase 3 regression suite (run_tests_phase3_regress.sh, a
  BIN-repointed copy of run_tests_phase3.sh, log
  input-regress.log): **PASS=30 FAIL=0**.
- Caveat 1 (harness env, not a code regression): the phase3
  harness predates the Cloudflare slice's derived link_id. Run
  WITHOUT MUSE_LINK_ID, the agent derives link-<device pubkey
  16hex> while the CLI defaults to dev-link, so every pairing
  fails ("device has not announced a code yet") — the
  coordinator's first attempt scored PASS=6 FAIL=24 for exactly
  this reason. With MUSE_LINK_ID=dev-link exported: 30/30.
- Caveat 2 (flake): the worker's earlier regression run showed
  test7 (proc start/list/kill) failing once — the test's
  proc_id extraction raced the streamed "proc-hello" echo
  output, so proc-kill got a bogus id (ok=false). It did not
  reproduce in the coordinator's full re-run (test7 PASS).

## I4 — Unit tests: PASS

`cargo test -p link-core` (coordinator run): **7 passed, 0
failed**:

```
test gui::tests::key_combo_valid ... ok
test gui::tests::key_combo_rejected ... ok
test gui::tests::type_cap_and_input_validation ... ok
test gui::tests::snapshot_store_eviction_ttl_and_nodes ... ok
test gui::tests::batch_caps_and_step_validation ... ok
test gui::tests::batch_digest_shape_and_no_text_leak ... ok
test device::tests::relay_connect_url_examples ... ok (pre-existing)
```

## I5 — On-PC proof: DEFERRED

Out of this build's gate per spec (PC unreachable at spec time).
Parent runs it post-merge: Notepad set_value/type + screenshot +
audit check.

## I6 — input_batch (spec amendment): PASS

Unit coverage under I4 (step cap 50 ok / 51 err, wait cap, digest
fragments, digest never contains the typed text). Live tests in
the same suite run as I1:

```
PASS: B1  stop-on-error: steps [wait 10ms, click, type] approve
          once -> results len 2, failed_index=1, error = "gui not
          supported on this platform"; exactly ONE
          approval_requested (detail "batch (3 steps): wait 10ms,
          click, type(17 chars)"); audit input_batch line
          "done=1 failed_index=Some(1)"; typed text absent from
          agent data (leak: 0)
PASS: B2  deny -> "approval denied", no input_batch execution
          audit line added
PASS: B3  all-wait batch -> exit 0, results all ok,
          failed_index null (non-GUI steps execute on Linux)
PASS: B4  51 steps -> "input_batch exceeds 50 steps (51 given)",
          refused BEFORE approval (approval_requested count
          unchanged 3/3)
```

## Flag: queued GUI input executes stale (spec asked for a flag)

uia_action, input, and input_batch are in is_request() in BOTH
relays, so they queue while the device is offline and flush on
reconnect (proven live for single input by T9). A queued click or
batch therefore executes against whatever desktop state exists at
reconnect time, potentially minutes after its approval. This
matches the pre-existing queued-exec semantics (Phase 3 Q3
precedent) and the spec's instruction to flag rather than change
semantics. If a staleness guard is wanted (e.g. a TTL on queued
gui requests), it is a follow-up slice.
