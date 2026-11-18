# Pairing-race fix evidence — branch agent/20261118-pairing-race

Date: 2026-11-18. Contract: ~/workspace/muse-pc-app/SPEC_PAIRING_RACE.md
(base master eaf19ab). Implementation commit: 52c8fab.
No claim below stands without a transcript or an exit code in
this file.

## The change (relay only)

`git diff eaf19ab HEAD --stat`: exactly one file,
`app/crates/relay/src/main.rs`, +10/-2. No other crate touched,
so no CI run is required for this slice (spec Q4).

In the client-hello branch, when `!room.paired`:

- Before: if `expected_pairing_code` was `None` (device has never
  announced a code), the client was accepted "for back-compat"
  (pre-device queueing). Its signed requests queued and were later
  flushed to a pin-less device, which refused them as
  `bad signature`; the link stayed unpaired on that connection.
- After: the `None` case aborts the connection exactly like a
  wrong code, with the bail message
  `pairing required or wrong code: device has not announced a code yet`
  (surfaced in the relay log as `conn N ended: ...`). The stale
  back-compat comment now states the rule: queueing is for paired
  links only.
- Code-expected behavior (match pairs, mismatch rejects),
  re-pairing, paired-link queueing, device hello handling, and
  persistence: unchanged code paths.

## Gates (exact exit codes)

| Gate | Result |
|---|---|
| Offline desktop-excluded copy build (scratch copy of worktree sources, crates/desktop + member removed, `cargo build --offline`) | **exit 0** (4m42s) |
| Live suite (extended Phase 3 harness, binaries from that build) | **PASS=30 FAIL=0, suite exit 0** (28 baseline + Q1 + Q3) |
| CI | not required, not run (relay-only change; spec Q4) |

Suite harness: ~/workspace/.tmp-build/phase3-assets/run_tests_phase3.sh
(extended in place: BIN repointed to the race-copy build, stacks
J/K added, the stale start_stack comment updated to the new rule).
Full run log: ~/workspace/.tmp-build/race-suite.log.

## Criteria

### Q1 PASS — pre-device client rejected, no Welcome, reason logged

New stack J: fresh relay on port 9211 with fresh state, NO device
ever started. Three connection attempts:

```
----- TEST Q1: client before any device hello is rejected, no Welcome, relay logs not-announced -----
raw-with-code: CLOSED
CLOSED / raw-no-code: CLOSED
CLOSED / cli exit: 1 err: Error: relay error: WebSocket protocol error: Connection reset without closing handshake / not-announced log lines: 3
PASS: testQ1
```

- Raw client presenting pairing code `123456`: connection closed
  before Welcome (`CLOSED`, no `WELCOMED`).
- Raw client presenting no code: same.
- Keyed `muse-link state`: exit 1 (connection reset by the relay
  abort, no Welcome processed).
- Relay log contains 3 lines matching `has not announced a code
  yet` (one per rejected connection).

### Q2 PASS — normal-order pairing unchanged

Covered by the existing suite on the same run, all green:
TEST 1 (signed exec held, signed approve runs it, `pair A exit: 0`),
TEST 6 (nocode/wrong rejected, right code pairs, code rotates,
burned code rejected), TEST 6b (device pubkey TOFU), TEST 6c
(re-pair replaces the pin), E2a/E2b, E3/E4, F1/F2/F3. Summary
line: `PASS=30 FAIL=0`.

### Q3 PASS — paired-link queueing still works

New stack K (port 9212, exec tier Allow): pair with the device
online, kill the agent, connect a client while the device is
offline, restart the agent:

```
----- TEST Q3: paired link, device offline: client welcomed device_online=false, signed exec queues, flushes on reconnect -----
pair K exit: 0
offline-note seen: 0 / exec exit: 0 out: q3-queued
PASS: testQ3
```

- The client's Welcome carried `device_online=false` (the CLI's
  "device offline; request will queue at the relay" note appeared
  on stderr, matched by the harness).
- Its signed `exec echo q3-queued` queued at the relay, flushed
  when the device reconnected, and completed: exit 0, stdout
  `q3-queued`.

### Q4 PASS — no regressions, build green

Full suite on the fixed binaries: `PASS=30 FAIL=0`, suite exit
0; offline copy build exit 0 (above). Only the relay crate
changed, so per spec no CI run is required; none was run.

## Notes

- The Phase 3 harness's baseline sequencing (wait for the
  device's Connected event before pairing) is still required and
  still in place; with the fix, a client that races the device
  now fails fast at hello instead of silently wedging the link.
- Master advanced concurrently during this build (a55e4bd,
  console nav keys) on top of the branch base eaf19ab; the branch
  diff against its base remains the single relay file above.
