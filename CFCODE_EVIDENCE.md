# CF Pairing-Code Persistence Evidence

Branch: `agent/20261119-cf-pairing-code-persist` off master `f298fb3`
Fix commit: `b26e14f` (cloud-relay only; no Rust changes)

## Defect

`cloud-relay/src/index.ts` kept the expected pairing code in
`this.expectedPairingCode`, an in-memory Durable Object field,
explicitly never persisted (it mirrored the Rust relay, whose process
memory is durable for the session). A DO isolate can be evicted
while its websockets hibernate; the code was then lost and every
later client pairing attempt was closed with 1008 ("relay closed the
connection"), even with the correct code. Live repro 2026-11-19: the
real PC device connected to the production relay and announced its
code; a client pairing attempt with the correct code a few minutes
later was closed. Pairing within seconds of the announcement (the
W1 gate pattern) succeeded, which is why no suite caught it.

## Fix (cloud-relay/src/index.ts only, +27/-10)

- `expected_pairing_code` added to the state cache (default null);
  `loadState` restores it from the meta table (it loads any meta row
  whose key exists in the cache) and `saveState` writes it alongside
  `device_pubkey`, `paired`, `client_pubkey`,
  `pairing_completed_pending`.
- Device hello announcement: sets `state.expected_pairing_code` and
  marks the state dirty so it is persisted by the existing
  `saveState()` call in the hello handler.
- `pairing_code` rotation frame (handleForward): loads state, sets
  the replacement code, calls `saveState()` immediately.
- Burn on successful pairing (both the unpaired-room branch and the
  paired-room re-pair branch): clears `state.expected_pairing_code`
  and marks dirty; the existing hello-handler `saveState()` persists
  the clearing.
- The constructor comment now documents the divergence from the Rust
  relay and why (DO isolate eviction vs durable process memory).
- Wire protocol and all other behavior unchanged. Rust relay
  untouched. `git diff f298fb3..HEAD --stat`: only
  `cloud-relay/src/index.ts` and `cloud-relay/tests/run.mjs`.

## Gates

### CF suite (worktree cloud-relay, `npm install` then `npm test`)

PASS=19 FAIL=0. Baseline was 14 (C1.1-C1.11, C2.0, C2.1, C2.2), all
still passing. Five new tests regress this defect; the harness
expresses it directly because it already restarts `wrangler dev`
against the same persist dir (fresh isolate, same DO storage):

- C3.0 setup: device announces code `333333` in its hello, leaves
  unpaired, before restart.
- C3.1: after the restart, a client pairs with `333333` and gets a
  welcome. PASS.
- C4.0 setup: device announces code `444444` via a `pairing_code`
  rotation frame, leaves unpaired, before restart.
- C4.1: after the restart, a client pairs with `444444`. PASS.
- C3.2: after a SECOND restart, the burned code `333333` stays
  burned: the pending C3.1 pairing is delivered to the reconnected
  device (client_key + pairing_completed), and re-presenting `333333`
  produces no new pairing_completed and no client_key (no pin
  replacement). PASS.

### Negative control (new tests vs unfixed code)

Same extended suite run in a scratch copy with `src/index.ts`
restored from f298fb3: PASS=16 FAIL=3.

- C3.1 FAIL: "timeout waiting for welcome; frames=[] closed=true
  code=1008" — the exact production symptom.
- C4.1 FAIL: same 1008 close.
- C3.2 FAIL: downstream (no pending pairing to deliver, because
  C3.1's pairing never happened).

So the new tests fail on the defect and pass on the fix.

### W1 live suite vs production

`run_tests_wss.sh` with BIN pointed at a desktop-excluded scratch
build of this branch (rsproxy `.cargo/config.toml` copied in,
`cargo build --offline` exit 0): PASS=5 FAIL=0, signed exec over
wss returned the run's `WSS_OK` marker, no CryptoProvider panic.
The relay side was the currently deployed (unfixed) Worker, proving
the branch's Rust client/agent still speaks the production protocol
unchanged. (The fix is Worker-side only and is deployed by the
parent after merge.)

### cargo test -p link-core

11 passed, 0 failed (exit 0). Sanity only; the branch changes no
Rust. Note: running cargo in the worktree regenerated
`app/Cargo.lock` locally (full re-resolution); it was reverted with
`git checkout -- app/Cargo.lock` and is not part of the branch diff.

### Not run

- Windows CI: not needed, no Rust changes (per task contract).
- Delayed pairing against production: belongs to the parent after
  deploying the fixed Worker (announce, wait minutes, pair). The
  local restart-based C3/C4 tests are the strongest pre-deploy
  expression of the same condition.
