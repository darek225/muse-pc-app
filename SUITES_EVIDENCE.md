# Suites-in-Repo Evidence (SPEC_SUITES_IN_REPO)

Branch: `agent/20261120-suites-in-repo` off master `8b13377`
Code/docs tip verified by CI: `bad2a6e` (single commit: 12 files,
1863 insertions — tests/protocol/*, RECOVERY.md, .gitignore).
This evidence file is a docs-only commit on top of that tip.

## Why

On 2026-11-20 VM storage cleanups pruned the scratch dir holding
the ONLY copies of the protocol test suites that had gated every
Muse PC slice since Phase 3. They were never committed. This slice
reconstructs them from the evidence files at the repo root and
commits them under `tests/protocol/`, plus `tests/protocol/
README.md` (build/run instructions + the rule that future gates
run from a clean clone) and `RECOVERY.md` (operator recovery
procedures, no secrets). The Cloudflare suite already lived in
the repo (`cloud-relay/tests/run.mjs`); `run_tests_cf.sh` wraps
it into the common contract.

## Verification method

The coordinator did NOT rely on the worker's runs. All counts
below are the coordinator's own runs from a CLEAN CLONE of the
branch (fresh directory, committed files only), with binaries
built from that clone (desktop-excluded scratch copy, rsproxy
`.cargo/config.toml` copied in, `cargo build --offline` exit 0),
and the clone's own `tests/protocol/` scripts pointed at those
binaries via `BIN`. Worker runs in the worktree produced
identical summaries.

## Criterion 1 — clean clone: phase3/input/jobs/windows

- run_tests_phase3.sh: `SUMMARY: PASS=30 FAIL=0`, suite exit 0.
  (One cosmetic harness note, "agent K never connected", prints
  inside the Q3 offline-queue flow; the check itself passes —
  Q3's client connects while the device is intentionally down.)
- run_tests_input.sh: `SUMMARY: PASS=13 FAIL=0` — with one
  disclosed exception, see "Flake record" below.
- run_tests_jobs.sh: `SUMMARY: PASS=5 FAIL=0` (J1-J5, incl. the
  J5 nested-tree kill regression from SPEC_PROCKILL).
- run_tests_jobs_stress.sh: `J4-STRESS: 10/10`,
  `SUMMARY: PASS=1 FAIL=0`.
- run_tests_windows.sh: `SUMMARY: PASS=6 FAIL=0` (WIN1-WIN6).

## Criterion 2 — CF suite + W1

- run_tests_cf.sh from the clean clone (wrapper runs
  cloud-relay's `npm test` against local `wrangler dev`,
  including the C3/C4 pairing-code persistence/restart tests):
  suite `PASS=19 FAIL=0`, wrapper
  `SUMMARY: PASS=19 FAIL=0`.
- run_tests_wss.sh skip mode (no MUSE_RELAY_URL): 5 `SKIP:`
  lines with the reason, a visible `SKIPPED:` note, and
  `SUMMARY: PASS=0 FAIL=0`, exit 0.
- run_tests_wss.sh live mode from the clean clone
  (MUSE_RELAY_URL=wss://muse-pc-relay.darekanderson.
  workers.dev): `SUMMARY: PASS=5 FAIL=0`, panic flag 0.

## Criterion 3 — unit tests

`cargo test -p link-core --offline` in the clean-clone build:
`15 passed; 0 failed`.

## Criterion 4 — no secrets / no hardcoded paths

`git grep` over every file changed by this branch (12 files):
no `home/hatch`, no `tmp-build`, no 64-hex secret-shaped string,
no pairing code. (Pre-existing evidence files from earlier
slices DO contain historical scratch paths in their transcripts;
they are not files of this branch and were not rewritten.)
`.gitignore` gained `*.key`, `relay-state.json`,
`tests/protocol/tmp/`, `tests/protocol/*.log`, and
`cloud-relay/node_modules/` so keys, relay state, and test
scratch cannot be committed by accident.

## Criterion 5 — Windows CI

`build-windows` run **44818309626** (workflow_dispatch on the
branch), verified by the coordinator via `gh run view`:
completed, conclusion **success**, headSha
`bad2a6ec637eb55dc67be4c0be4619d291fd137f` = branch tip at
dispatch time. The tests/ additions do not affect the app build.

## Criterion 6 — reconstruction gaps (honest list)

The original scripts are unrecoverable; checks were rebuilt from
the evidence files. Three checks are closest-equivalent rather
than byte-equivalent, disclosed by the worker and accepted by
the coordinator:

1. **Input T1 (uia-act)**: on Linux no real UIA snapshot can
   exist (`uia_snapshot` itself returns the platform error), so
   uia-act targets a synthetic snapshot id. The check asserts
   the same ordering contract as the original: approval gate
   first (`approval_approved` capability=gui precedes
   `gui_error kind=uia_action` in the audit), platform error
   returned to the client only after approval.
2. **Windows WIN5**: on Linux there are no successful window
   ops, so the asserted `window_list`/`window_raise` audit lines
   are the descriptor-bearing forms that exist here (approval
   details + `gui_error kind=window_list/window_raise`), plus
   the no-content-blob check. The live Windows audit lines are
   exercised by the parent's on-PC proofs, as in the original
   slice (WINDOWS_EVIDENCE NOT-CLAIMED section).
3. **Phase3 test6b/F2**: the wrong-key-device client assertion
   uses the evidence harness's own convention (exit 124 from a
   `timeout` wrapper); all other assertions (relay mismatch log,
   pinned device reconnects, state exit 0) are as evidenced.

No other check needed substitution: all remaining inventories
(phase3 baseline 19 + GUI 9 + race Q1/Q3, input T2-T9/B1-B4,
jobs J1-J5, windows WIN1-WIN4/WIN6, W1's 5, CF's 19 via the
in-repo suite) map to assertions named in the evidence files.

## Flake record (honesty)

The coordinator's FIRST clean-clone input run scored
`PASS=12 FAIL=1`. The failing check's identity was not captured
(the run's output was tail-truncated). Six subsequent
consecutive clean-clone runs all scored `PASS=13 FAIL=0`. The
historical harnesses had known timing flakes of this shape
(e.g. the proc-id extraction race recorded in INPUT_EVIDENCE
I3). The gate is reported as PASS on 6/7 coordinator runs with
the single flake disclosed here rather than hidden; if it
recurs, capture the full log before re-running.

## Harness bug found during reconstruction

The worker's first phase3 run scored 11/30 because the port
allocator ran inside a command substitution, handing every
stack the same port. Fixed with a stateful allocator; re-runs
are 30/0 (worker and coordinator). Recorded here so the next
reader trusts the final numbers, not the first attempt.
