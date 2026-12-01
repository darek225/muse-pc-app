# TASK_SPEC: Muse PC hardening pass (2026-11-30)

## Objective
Fix the defects and feature gaps noticed in live Muse PC use, VM-side only, and prove each fix with the repo's own test suites. Darek is using his PC tonight: NO live PC actions, no link commands beyond read-only state, no deploys to the device. PC live verification is a later parent step.

## Setup (coordinator contract)
- Repo: ~/workspace/muse-pc-app (origin darek225/muse-pc-app, base master @ 350c933).
- Fresh git worktree on branch `agent/musepc-hardening` off origin/master. Never build on the main tree. Stage explicit paths only, never `git add -A`.
- Lock file: ~/workspace/muse-pc-app/../musepc-hardening-lock.json with {"status","started_at","heartbeat","phase","last_commit_sha"} refreshed every <=15 min and on every commit/push/gate run.
- Terminal states only: `awaiting-merge` with gate_summary (exact counts) or `failed` with failure_reason. Never merge to master yourself; push the branch and report.
- Honest-skip rule: if an item is already fixed or non-viable, no padding commits; report why with evidence.
- Progress log: append one row per finished item to HARDENING_PROGRESS.md in the worktree, at the moment it finishes, with its check result.

## Items (each: diagnose mechanism first, fix, test)

### B1. muse-link read fails on UTF-16 files
Evidence: TOOLS.md (2026-11-26): `muse-link read` fails with a bare `error: read <path>` on UTF-16 files; PowerShell Out-File defaults to UTF-16LE, so PC status/log files are unreadable until hand-converted. This masked the Angelo install state for hours.
Fix: the read path (device host file-read handler and/or CLI) detects UTF-16LE/BE (BOM or null-byte pattern) and returns decoded UTF-8 text. Non-text/binary files keep current behavior. Error messages for genuinely unreadable files must name the reason.
Criterion: a test writes UTF-16LE, UTF-16BE, and UTF-8 files and reads all three back byte-identical as text; existing protocol suite still green.

### B2. API full-lane 30s first-frame window too tight
Evidence: API_EVIDENCE.md follow-ups (2026-11-26): the 30s first-frame window is tight for the full lane.
Fix: make the first-frame timeout configurable with a longer full-lane default, or replace the fixed window with a progress/heartbeat-based liveness check, whichever fits the existing SPEC_API design with least new surface. Record the choice in the progress log.
Criterion: protocol/API tests cover a slow first frame (>30s simulated) completing on the full lane and a genuinely dead lane still timing out.

### B3. muse-link write panics on stdin misuse
Evidence: TOOLS.md: `muse-link write <device-path> <local-file>` takes a local file path; piping content via stdin panics the CLI.
Fix: no panic on any argument shape; either support `-` as stdin source or fail with a one-line usage error naming the expected form.
Criterion: CLI invoked with piped stdin and missing/invalid file arg exits non-zero with a clear message and no panic/backtrace; normal write path test still passes.

### B4. Bad-signature refusals are undiagnosable from the client side
Evidence: 2026-11-27/28 incident: a re-pair rotated the pinned client key; lanes got bad-signature refusals with no surface telling the operator the key had changed (the GI lane's watchdog was blinded until manual alignment).
Fix (VM-side scope): the CLI/relay-facing error for a signature failure must be distinguishable from a device-offline error in the CLI output and logs, and `muse-link state` failure output must say which failure class occurred. If the distinguishing information does not exist in the protocol today, add it (frame/error code) with a protocol test.
Criterion: tests simulate wrong-key and offline-device cases and assert the two operator-facing messages differ and name the class.

### F1. No link health history
Gap: `muse-link state` gives an instant snapshot only. The 2026-11-29 offline alert was ad hoc; there is no last-seen / reconnect history to diagnose drops after the fact (LINK_STABILITY work diagnosed Modern Standby by hand).
Fix: device host keeps a small rolling connection log (connect/disconnect timestamps, reason when known) under its existing data dir, and `muse-link health` (new subcommand) prints current state plus the recent events. Keep it bounded (ring buffer or capped file).
Criterion: tests cover log append/cap/readback and the health command output shape; no change to the wire protocol beyond what B4 needs.

### A1. Audit sweep
Run the full in-repo suites (tests/protocol/ and any cargo/npm test targets) on the base tree BEFORE changes and record exact pass/fail counts in the progress log as the baseline. Grep the codebase and SPEC_*.md / *_EVIDENCE.md files for other explicitly queued improvements or known limitations; list any found in the progress log as FOUND items with file:line evidence. Do NOT fix FOUND items beyond B1-B4/F1 in this pass; the parent scopes them after.

## Out of scope
- Any live action on Darek's PC, any deploy, any change to the Cloudflare relay's deployed state, any change to pairing/keys themselves.
- Windows GUI behavior changes (no way to verify from the VM tonight).
- Merging to master.

## Execution limits
- Max 3 fix attempts per item; on the third failure, mark the item failed with the diagnosis and move on.
- Every commit names its item (B1, B2, ...). One item per commit where practical.
- Final report format: item list with PASS/FAIL each, evidence (test names + exact counts, commit SHAs), baseline vs final suite counts, FOUND list from A1.
