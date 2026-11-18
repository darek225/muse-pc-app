# SPEC — Fix: pre-device pairing race (unpaired links must not queue)

Date: 2026-11-18. Base: master dab9d04 (Phase 3 merged).
Found during Phase 3 testing (PHASE3_EVIDENCE.md finding 1);
pre-existing, not introduced by Phase 3.

## The bug

Relay, client hello handling: when a link is not paired and the
device has never announced a pairing code
(`expected_pairing_code == None`), the relay accepts the client
"for back-compat" (pre-device queueing). The client's signed
requests queue. When the device later connects and announces its
code, the relay flushes the queue to a device that has no client
pin (pairing never completed), and the device refuses the frames
as `bad signature`. The link stays unpaired on that connection
forever: the client was welcomed, so it never presents a code.

Pre-device queueing exists for a **paired** link whose device is
temporarily offline. For an **unpaired** link it can never
succeed: queued requests can never be authorized.

## The fix (relay only, unless a test proves otherwise)

In the client-hello branch, when `!room.paired`:

- If `expected_pairing_code` is `None` (device has never
  announced a code), reject the connection like a wrong code:
  abort with a pairing-required error
  (`pairing required or wrong code` class; log line must say the
  device has not announced a code yet).
- If a code is expected, behavior is unchanged (match pairs,
  mismatch rejects).

No other branch changes. Paired-link behavior, re-pairing,
queueing for paired links, device hello handling, persistence:
unchanged.

Also update the stale "accept for back-compat" comment to state
the rule: queueing is for paired links only.

## Criteria

- **Q1** Fresh relay + fresh device state: a client connecting
  before any device hello (with or without a pairing code) is
  rejected, receives no Welcome, and the relay logs the
  not-announced reason. Live test in the suite.
- **Q2** Pairing still works in the normal order: device hello
  (announces code) → client with the code pairs → signed exec
  completes (covered by the existing suite; must stay green).
- **Q3** Paired-link queueing still works: pair, device
  disconnects, client connects while the device is offline →
  welcomed with device_online=false, its signed exec queues,
  device reconnects → queue flushes → exec completes. New live
  test.
- **Q4** Full live suite (28 tests from Phase 3 harness at
  ~/workspace/.tmp-build/phase3-assets/, extended with Q1/Q3)
  passes with zero regressions; offline desktop-excluded copy
  build exit 0. No CI run required for this slice (no Windows
  code touched); if any non-relay crate changes, CI becomes
  required — say so in the evidence.

## Execution

Coordinator contract per local_coordinator_ops: fresh worktree +
branch `agent/20261118-pairing-race`, lock
~/workspace/muse-pc-app-overnight/LOCK_RACE.json with heartbeat,
terminal state awaiting-merge or failed, evidence file
RACE_EVIDENCE.md with per-criterion transcripts and exit codes.
Parent re-runs the suite before merging. `git add` explicit
paths only. Never merge.
