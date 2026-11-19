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
