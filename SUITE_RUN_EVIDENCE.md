# SUITE_RUN_EVIDENCE.md

Full committed protocol suite run, 2026-11-21, coordinator branch
`agent/20261120-suite-run` off master `d4a8dee`. Route: git worktree
off the standing clone (no fresh clone), build tree and TMPDIR on
the home volume under `~/workspace/.tmp-build/` (/tmp is a 512 MB
tmpfs and must not hold build trees). Binaries built from a
desktop-excluded scratch copy of `app/` per tests/protocol/README.md
(cargo build --offline, exit 0).

## Suite results (master code, before this branch's test additions)

| Suite | Result |
|---|---|
| link-core unit tests (`cargo test -p link-core --offline`) | 15 passed, 0 failed |
| Phase 3 (`run_tests_phase3.sh`) | PASS=30 FAIL=0 |
| Input (`run_tests_input.sh`) | PASS=13 FAIL=0 |
| Jobs (`run_tests_jobs.sh`) | PASS=5 FAIL=0 |
| Jobs stress (`run_tests_jobs_stress.sh`) | J4-STRESS 10/10, PASS=1 FAIL=0 |
| Windows (`run_tests_windows.sh`) | PASS=6 FAIL=0 |
| CF (`run_tests_cf.sh`, wrangler dev) | PASS=19 FAIL=0 |
| WSS (`run_tests_wss.sh`, LIVE vs production `wss://muse-pc-relay.darekanderson.workers.dev`) | PASS=5 FAIL=0 (pairing-json, agent-wss-connected, wss-state, wss-exec, no-cryptoprovider-panic) |

No failures in any suite. No production-code fixes were needed.

The WSS run is the live end-to-end available tonight: the physical
PC is offline (owner traveling); the suite runs local agent/client
binaries against the production Cloudflare relay with a throwaway
link_id, so the production relay, pairing, signing, and exec path
were exercised live.

## Coverage extension: C5, rotated pairing code survives restart

The known sharp edge is pairing persistence under Durable Object
eviction. Reading `cloud-relay/tests/run.mjs` showed the uncovered
edge: C1.6 covers code rotation within one session; C3/C4 cover a
FIRST announced code surviving a restart; C3.2 covers a burned code
staying burned. None covered a code produced by ROTATION after a
successful pairing: pair (burns code A), rotate to code B, restart.
Code B is written by the `pairing_code` rotation path after the
burn cleared the expected code; if that write were memory-only
(the original defect class fixed in `b26e14f`), B would be lost on
restart and the legitimate next client could never pair.

Added to `cloud-relay/tests/run.mjs`:

- C5.0 (phase 1, before the restarts): device announces code A
  (555555), client 1 pairs (burns A), device rotates to code B
  (666666) via a `pairing_code` frame, device leaves.
- C5.1 (phase 3, after both restarts): burned code A must not pair
  (normal connect on the paired room, no pairing frames); rotated
  code B must pair a new client (pin replacement,
  pairing_completed before client_key).

Suite count 19 -> 21; `tests/protocol/README.md` and
`tests/protocol/run_tests_cf.sh` counts updated to match.

Extended CF suite result: **PASS=21 FAIL=0**, C5.0 and C5.1 pass
against the current relay code. No relay bug exposed; no
production code changed by this branch.

### Negative control (the new test has teeth)

The extended suite was also run against the pre-fix relay
(`git show f298fb3:cloud-relay/src/index.ts`, in-memory
`expectedPairingCode`): **PASS=16 FAIL=5**. C3.1 and C4.1 fail with
close 1008 (the original production symptom), C3.2 fails
downstream, C1.6 fails, and C5.1 fails with the designed symptom:
the rotated code is gone after restart, so the re-pair
`client_key` never arrives. The worktree's `index.ts` was restored
to master afterward (verified clean in git status).

## Branch contents

Test coverage + docs only:

- `cloud-relay/tests/run.mjs` (C5.0/C5.1 + header refresh)
- `tests/protocol/run_tests_cf.sh` (count comment 19 -> 21)
- `tests/protocol/README.md` (CF row 19 -> 21, C5 noted)
- `SUITE_RUN_EVIDENCE.md` (this file)

Windows CI: the branch tip's GitHub Actions run was verified green
by the coordinator; the run ID is in the coordinator's terminal
report to the parent agent.
