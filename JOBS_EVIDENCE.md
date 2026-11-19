# JOBS_EVIDENCE: long-job supervision (SPEC_LONG_JOBS.md)

Branch: agent/20261118-long-jobs, base master 759d4b5.
Build: desktop-excluded scratch copy (~/workspace/.tmp-build/jobs-copy),
`cargo build --offline` exit 0. `cargo test -p link-core --offline`:
10 passed, 0 failed (3 new ring-buffer tests: 2000-line cap with
drop-oldest boundary at line 501, 512 KB byte cap, byte-cap order).

Live suite: ~/workspace/.tmp-build/phase3-assets/run_tests_jobs.sh
(BIN=jobs-copy target/debug, MUSE_LINK_ID=dev-link), run twice,
identical results both runs.

- J1 PASS: mid-run `proc tail` header `found=true status=running
  exit_code=none started_at=... last_output_at=...`, lines 1-3+
  present; after proc-kill, tail header status=exited with the
  retained tail (line-1 present).
- J2 PASS: starter CLI killed before finish; fresh CLI proc list
  entry: `exited started_at=... last_output_at=... exit_code=3
  timed_out=false <cmd>`; proc tail recovered both lines with
  exit_code=3.
- J3 PASS: proc write to `cat` returned `ok=true bytes=19`; tail
  showed the echoed secret line; audit.jsonl has exactly the
  proc_write record with `bytes=19` and the written text appears
  nowhere in the audit file (leak flag 0).
- J4 PASS: proc emitted 2500 numbered lines; `proc tail <id> 5000`
  returned exactly 2000 lines, first = 501, last = 2500.
- JOBS SUITE SUMMARY: PASS=4 FAIL=0.

- J5 (partial, worker scope): phase3 suite PASS=30 FAIL=0; input
  suite PASS=13 FAIL=0 (both against the jobs build,
  MUSE_LINK_ID=dev-link). Note: run_tests_phase3.sh as stored
  hardcodes BIN to the race-copy build; it was run from a copy
  whose only change is BIN made env-overridable. CF suite not run
  by the worker (coordinator runs cloud-relay/tests/run.mjs).
  Windows CI not run by the worker.
- J6: DEFERRED (on-PC Blender acceptance; parent runs it when the
  PC is reachable). Driver asset jobs/blender_render.py verified
  with `python3 -m py_compile` exit 0 only.

Deviations / design choices flagged:
- ProcTailResult for an unknown proc_id returns found=false with
  status "exited" and all timestamps None (spec fixes the status
  vocabulary to running/exited; found carries the real signal).
- proc_write CLI appends a trailing newline (line-oriented input);
  the audited byte count includes it (J3: 18 chars + newline = 19).
- ProcEntries payload is now structured (ProcEntry); the only
  in-workspace consumers were device.rs and the CLI, both updated.
  CLI proc-list output changed from `exited(N)` text to
  `exited started_at=... last_output_at=... exit_code=...` fields;
  each line still starts with the bare proc_id.

## Coordinator independent verification (2026-11-18/19)

Re-run by the coordinator against its own desktop-excluded scratch
build of the branch tip (~/workspace/.tmp-build/jobs-eval), not the
worker's binaries:

- Offline scratch build: exit 0. `cargo test -p link-core`: 10
  passed, 0 failed.
- Jobs suite (run_tests_jobs.sh): PASS=4 FAIL=0 (J1-J4).
- Phase 3 regression suite: PASS=30 FAIL=0. Input suite: PASS=13
  FAIL=0. Both with MUSE_LINK_ID=dev-link.
- CF suite (cloud-relay, `npm test` vs wrangler dev): PASS=14
  FAIL=0 — includes the relay restart/persistence checks with
  proc_tail/proc_write in REQUEST_TYPES.
- Windows CI: run 44457951532 on tip c9ee1e3, completed SUCCESS.
- Diff spot-checks by the coordinator: proc_write audit detail is
  exactly `{proc_id} bytes={n}` in device.rs; "proc_tail" and
  "proc_write" added to is_request() in the Rust relay and to
  REQUEST_TYPES in cloud-relay/src/index.ts; no other relay
  changes.

Final criteria: J1 PASS, J2 PASS, J3 PASS, J4 PASS, J5 PASS
(build + all suites + Windows CI), J6 DEFERRED (parent, on-PC).

## Fix addendum: EOF-gated ProcDone (J4 flake)

Defect: in `app/crates/link-core/src/procs.rs` the waiter task set
`slot.done` and sent `Msg::ProcDone` as soon as `child.wait()`
resolved, while the two `spawn_pipe_reader` tasks drained the
child's pipes into the per-proc ring buffer independently with no
EOF coordination. A `proc_tail` served in that window returned a
partial tail. Reproduction (parent, pre-fix): `seq 1 2500` -> tail
returned 1621 lines, first=1, last=1621 instead of the complete
2000 / 501 / 2500. ProcOutput frames could also arrive after
ProcDone.

Mechanism (fix commit cbef086): JoinHandle EOF gating.
`spawn_pipe_reader` now returns the spawned task's
`tokio::task::JoinHandle<()>`; `ProcSlot` gained
`reader_handles: Mutex<Vec<JoinHandle<()>>>` (empty at slot
creation). `start()` creates the slot first, spawns the readers
passing `slot.clone()`, collects the handles and stores them into
`slot.reader_handles` BEFORE spawning the waiter. The waiter,
after its exit / kill / timeout select resolves, takes the
handles out of the slot (`std::mem::take` on the locked vec) and
awaits each one, ignoring join errors (a panicked reader cannot
hang the waiter); ONLY THEN does it set `slot.done`, clear
kill_tx, close stdin, and send ProcDone (finalize order otherwise
unchanged). Kill/timeout still terminate: the child is killed
first in those select arms, its pipes close, readers EOF, handles
resolve; no timeouts were added to the handle awaits. The module
doc comment now states the EOF-gating invariant: a proc entry is
not marked exited and ProcDone is not sent until both pipe
readers have reached EOF and flushed everything they read into
the ring buffer. No protocol changes; ring caps (2000 lines /
512 KB) and retention semantics unchanged.

New unit test: `exited_tail_is_complete_after_fast_high_volume_proc`
(`#[cfg(unix)]`, `#[tokio::test]`, in procs.rs's test module).
It loops 5 times: start `seq 1 2500` on a fresh ProcRegistry,
poll `registry.tail(&proc_id, 5000)` until status == "exited"
(15 s deadline), then assert lines.len() == 2000, first == "501",
last == "2500". Racy before the fix, deterministic after.

Stress: `~/workspace/.tmp-build/phase3-assets/run_tests_jobs_stress.sh`
(stack dir /tmp/jobs-stress, port 9402, BIN defaulting to the fix
build). Stack started once, paired once; 10 iterations of
proc-start `seq 1 2500`, wait for the starter CLI to exit (the
client's ProcDone receipt), then IMMEDIATELY `proc tail <id> 5000`
with the same assertions. Result: J4-STRESS: 10/10; every run
reported tail lines 2000, first 501, last 2500.

Gate results (fix build, desktop-excluded offline scratch copy
~/workspace/.tmp-build/jobs-fix-copy, BIN=~/workspace/.tmp-build/jobs-fix-copy/target/debug,
MUSE_LINK_ID=dev-link for all live suites):

- Scratch build `cargo build --offline`: exit 0.
- `cargo test -p link-core --offline` (in the scratch copy):
  11 passed, 0 failed (10 prior + the new EOF test).
- Jobs suite (run_tests_jobs.sh): PASS=4 FAIL=0.
- Jobs stress (run_tests_jobs_stress.sh): J4-STRESS: 10/10.
- Phase 3 suite (run_tests_phase3_fix.sh, a copy of
  run_tests_phase3_regress.sh whose ONLY change is the BIN line
  pointed at the fix build): PASS=30 FAIL=0.
- Input suite (run_tests_input.sh): PASS=13 FAIL=0.
- CF suite (cloud-relay, `npm test`): PASS=14 FAIL=0.
- Windows CI: run 44462750614 on tip cbef086 (triggered via
  `gh workflow run build-windows.yml` after no push-triggered run
  appeared), completed SUCCESS.

### Coordinator independent verification, fix slice (2026-11-19)

Re-run by the coordinator against its own desktop-excluded scratch
build of the branch tip cb4c5e5 (~/workspace/.tmp-build/jobs-verify-copy),
not the worker's binaries; fix diff read line-by-line first
(cbef086 touches only procs.rs: JoinHandle return, slot field,
handles stored before waiter spawn, waiter takes + awaits both
handles before setting done / sending ProcDone, exactly as spec'd):

- Offline scratch build: exit 0.
- `cargo test -p link-core`: 11 passed, 0 failed.
- Jobs suite (run_tests_jobs.sh): PASS=4 FAIL=0; J4 exact
  (2000 lines, first 501, last 2500).
- Jobs stress (run_tests_jobs_stress.sh): J4-STRESS: 10/10, every
  run exactly 2000 / 501 / 2500 on the coordinator's binaries.
- Phase 3 regression suite: PASS=30 FAIL=0. Input suite:
  PASS=13 FAIL=0. CF suite (npm test): PASS=14 FAIL=0.
- Windows CI: run 44462750614 verified via `gh run view`:
  completed, conclusion success, headSha cbef086 (the fix commit).

Fix-slice criteria: EOF gate implemented as prescribed, J4 stress
10/10 (worker + coordinator runs), all regression suites green,
Windows CI SUCCESS. J6 remains DEFERRED (parent, on-PC).
