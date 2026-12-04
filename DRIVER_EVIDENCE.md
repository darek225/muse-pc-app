# DRIVER_EVIDENCE — persistent driver slice

Branch: agent/20261203-persistent-driver (base master 0e9bc3f)
Spec: SPEC_DRIVER.md
Date: 2026-12-04

## Deliverables
- app/crates/link-core/src/driver.rs (167 lines, new): SENTINEL,
  encode_request, find_response + 7 unit tests.
- app/crates/link-core/src/lib.rs (+1 line): `pub mod driver;`
- app/crates/cli/src/main.rs (1279 lines total): `driver` group
  normalization (start/call/stop -> driver-start/driver-call/
  driver-stop), usage text, fresh_driver_id helper, 3 handlers.
- jobs/blender_driver.py (228 lines, new): resident Blender
  driver, ops ping/exec/eval/open/save/preview/shutdown.
- jobs/pycom_driver.py (220 lines, new): resident CPython driver,
  ops ping/exec/eval/sw_attach/sw_info/shutdown, lazy win32com.
- tests/protocol/run_tests_driver.sh (148 lines, new): D1-D6.
- SPEC_DRIVER.md (191 lines, new).

## Gates

### cargo test -p link-core --offline — PASS
40 passed, 0 failed (33 pre-existing + 7 new driver tests:
find_response_matches_sentinel_and_id,
find_response_ignores_noise_lines,
find_response_ignores_wrong_id,
find_response_skips_malformed_json,
find_response_empty_and_ready_line, encode_request_round_trip,
encode_request_extra_cannot_override_id_or_op).

### cargo build --offline -p link-core -p relay -p agent -p cli — PASS
Clean: 0 warnings, 0 errors (after two warning fixes during
development: an overwritten initial `result` in driver-call, and
the resulting needless `mut`).

### Protocol suite (BIN=app/target/debug) — PASS 6/6, first run
```
PASS: D1
PASS: D2
PASS: D3
PASS: D4
PASS: D5
PASS: D6
================ SUMMARY: PASS=6 FAIL=0 ================
```

### pycom driver direct smoke (VM CPython 3.12.3, stdin pipe) — PASS
Ready line, ping, exec x=41 / eval 41 / exec x+=1 / eval 42,
eval of an undefined name -> ok:false with traceback,
sw_attach -> {ok:false, attached:false, "win32com unavailable"},
unknown op -> ok:false, malformed line -> ok:false parse error,
shutdown -> ok + exit 0. The driver survived every error.

### Blender driver direct smoke (VM Blender 4.2.3 LTS) — PASS (with note)
Ready line reports blender_version "4.2.3 LTS". ping (3 default
objects), exec adding a cube with `result` returned (4 objects),
eval persistence, eval of Vector((1,2,3)).length, unknown op as
data, save (.blend written), open (object count + file path),
shutdown exit. Preview verified with the scene engine set to
Cycles CPU via exec: prev.png written (4033 bytes), driver alive
afterwards, resolution restored.
NOTE: a preview against the default EEVEE scene on this headless
VM kills the Blender process inside bpy.ops.render.render
(EEVEE needs a GPU/display context the VM lacks); no driver code
runs to catch a renderer segfault. The driver keeps the scene
engine per spec, and on the PC (real GPU/display) EEVEE renders
normally. The client-visible failure class for a dead driver
proc is driver call exit 5, which D6 covers. Preview on the PC
is part of live criterion L1.

### CI build-windows.yml — PASS
Run id: 47271957121 (workflow_dispatch on the branch)
Result: status=completed, conclusion=success (verified via
`gh run view --json status,conclusion`).
URL: https://github.com/darek225/muse-pc-app/actions/runs/47271957121

## Diagnosis log
- First `cargo test --offline` in the fresh worktree failed:
  "no matching package named once_cell found ... crates.io
  index". Mechanism: the main checkout carries an UNTRACKED,
  git-ignored app/.cargo/config.toml replacing crates.io with
  the rsproxy.cn mirror, and the local registry cache is keyed
  to that mirror; a fresh worktree has no such config, so
  offline resolution searched the (incomplete) crates.io index
  cache. Fix: copied the same ignored config into the worktree
  (it is git-ignored there too, so nothing extra is committed).
  Not a code defect; no retry of the same failing command was
  needed after the config was in place.
- No gate failed twice. No other failures.

## Deviations from the design brief
- `driver start` sends ProcStart with timeout_s=0 (no timeout)
  instead of the proc-start CLI default of 300s: a resident
  driver reaped at 300s would break the persistence the slice
  exists for. procs.rs already treats 0 as "no timeout". The
  design brief said "starts it via the existing proc_start
  path" without naming a timeout; recorded in SPEC_DRIVER.md.
- pycom ping also returns python_version, and both drivers
  answer a `shutdown` op in pycom (the brief lists shutdown only
  for Blender) — harmless supersets, same wire shape.
- sw_attach success response includes "revision" possibly null
  when the RevisionNumber call itself fails (guarded); the
  brief's "revision if callable" is implemented for both the
  property and method forms SolidWorks exposes.

## Live criteria (coordinator's PC phase)
- L1 (Blender on PC, preview incl. EEVEE): DEFERRED.
- L2 (pycom + running SolidWorks: sw_attach/sw_info): DEFERRED.
