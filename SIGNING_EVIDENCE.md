# Signing build evidence — branch agent/20261117-muse-pc-signing

Date: 2026-11-17. Contract: ~/workspace/muse-pc-app-overnight/SPEC_SIGNING.md
(Slice E frame signing + Slice F relay persistence, base master 37643ea).
Implementation commit: 5bdc71b. No claim below stands without a
transcript or an exit code in this file.

## Gate results (exact exit codes)

| Gate | Result |
|---|---|
| cargo build -p link-core -p relay -p agent -p cli (identical sources, desktop-excluded copy, --offline) | **exit 0**, 1m23s |
| cargo build in the copy (online) | exit 101: registry downloads stalled ("transfer too slow", 0 bytes) — egress intermittent as before; not used as a gate |
| Live suite (run 2, fixed harness, /tmp/run_tests_signing.sh) | **PASS=19 FAIL=0**, suite exit 0, 64s |
| npm run build (app/ui) | skipped per spec: UI untouched by this slice (no protocol display changes; git diff has no ui/ paths) |
| Desktop crate compile | not run on this VM (same WebKit/resolution limits as overnight). Compile-by-construction: the slice's link-core changes are additive protocol variants + a `pairing_code()` signature change with zero callers in desktop/agent sources (grep-verified); parent re-runs the Windows gate before merge (PC is up) |

Build notes:
- The worktree initially lacked the untracked app/.cargo/config.toml
  (rsproxy source replacement, a main-tree local file). Without it
  cargo resolved against the wrong registry cache and every build
  failed spuriously; with it, the offline copy build passes. The
  file stays untracked, as in the main tree.
- Cargo.lock change is one dependency edge: relay += serde (already
  locked at 1.0.229 via link-core/cli). Hand-applied to the lock and
  verified: the offline build accepts it as consistent. No new
  packages; the CLI needed no new deps (signing helpers live in
  link-core `keys`).

## Mechanism notes (choices the spec left open)

- **Pairing-code rotation:** the relay sends the device a
  `pairing_completed` frame the moment a pairing completes (or on
  the device's next hello if it was offline — a persisted
  `pairing_completed_pending` flag covers relay restarts). The
  device then generates a fresh code, rewrites pairing.json, audits
  `pairing_code_issued` (link_id only), emits the console event,
  and announces the new code to the relay in a `pairing_code`
  frame, which the relay adopts as the expected code and never
  forwards to clients.
- **Pin delivery:** the relay sends `client_key { pubkey }` to the
  device when pairing completes, and re-sends it on every device
  hello BEFORE flushing queued requests, so a reconnected device
  can verify queued signed frames. `pubkey: null` clears the pin
  (keyless re-pairing).
- **Spoof guard:** `client_key`, `pairing_completed`, and
  `pairing_code` are relay/device-only frames; the relay drops them
  when a client sends one (a forged client_key could otherwise
  clear the device's pin).
- **Device gate order:** Signed envelopes are verified first
  (Ed25519 over the exact payload bytes against the pin); while a
  pin exists, any unsigned request frame is refused before tiers /
  pause / approval handling. Pre-pin, unsigned requests behave as
  before (bootstrap). Local Tauri paths never touch this gate.
- **Persistence (Slice F):** $RELAY_STATE (default
  ./relay-state.json), written (tmp + rename) on every trust-state
  mutation, loaded at startup. Contents per link: device_pubkey,
  paired, client_pubkey, pairing_completed_pending — pubkeys and
  flags only. The store-and-forward queue stays in-memory.

## Live suite transcript (run 2, excerpts; full log /tmp/suite_run2.log at build time)

```
----- TEST 1: approve-once (signed exec held, signed approve runs it) -----
approval required: id=appr-1794933432334-14574-0 capability=exec detail=echo hi-approval
decision sent: approve_once for appr-1794933432334-14574-0
exec stdout: hi-approval exit: 0
PASS: test1
----- TEST 2: deny (side effect must not happen) -----
exec exit: 1 err: error: refused: approval denied by user
PASS: test2            (touch target verified absent)
----- TEST 3: approve --always persists tiers, second exec unprompted -----
first exit: 0 second: hi-second exit: 0 tiers: {"map":{"file_read":"allow","file_write":"ask","exec":"allow"}}
PASS: test3
----- TEST 4: approval timeout 5s -----
timeout exec: exit 1 after 5s err: error: refused: approval timed out
PASS: test4
----- TEST 5a: pause refuses exec BEFORE approval (signed SetPaused) -----
paused exec: exit 1 err: error: refused: link is paused on this PC (kill switch)
PASS: test5-pause
----- TEST 5b: file write+shadow+read+list -----
write2: wrote /tmp/sign-file.txt (shadow: .../shadow/1794933444940-_tmp_sign-file.txt)
read back: hello-v2 list hits: 1
PASS: test5-files
----- TEST 7: proc start/list/kill -----
proc_id: proc-1794933445048-14748-0
proc-list: proc-1794933445048-14748-0 running echo proc-hello; sleep 25
proc-kill: proc_kill proc-1794933445048-14748-0 ok=true
PASS: test7
----- TEST 8: mcp list + call (echo server) -----
server: echo / tool: echo:echo
mcp-call echo echo '{"hello":"world"}' returned the args as text content
PASS: test8
----- TEST 6: pairing (nocode/wrong rejected, right pairs, code rotates, burned) -----
nocode exit: 1 wrong exit: 1 right exit: 0 post-pair nocode exit: 0 rotated: yes
PASS: test6-pairing
----- TEST 6c: re-pairing with rotated code replaces the client pin -----
raw re-pair welcomed
old-key exec after re-pair: exit 1 err: error: refused: bad signature
PASS: test6c-replace
----- TEST 6b: device pubkey TOFU -----
relay log: device pubkey mismatch seen
agentA state exit: 0 wrong-key-device state exit: 124 agentA reconnect exit: 0
{"actor":"device","action":"device_key_generated","detail":"pubkey_fp=35d36d9173a5a216"}
{"actor":"device","action":"device_key_loaded","detail":"pubkey_fp=35d36d9173a5a216"}
PASS: test6b
----- TEST E2a: keyless raw client pairs (no pubkey), unsigned exec runs (no pin) -----
RECV {"type":"exec_output","id":"e2a1","stream":"stdout","data":"e2a-ran\n"}
RECV {"type":"exec_done","id":"e2a1","exit_code":0,"timed_out":false}
PASS: testE2a
----- TEST E2b: pin exists from keyed client, keyless unsigned exec refused -----
RECV {"type":"error","id":"e2b1","message":"refused: unsigned request"}
audit sig_refused: 1
PASS: testE2b           (touch target verified absent)
----- TEST E3/E4: tampered payload, wrong-key signature, unsigned frame -----
RECV {"type":"exec_done","id":"e3a","exit_code":0,"timed_out":false}            (valid signed exec ran)
RECV {"type":"error","id":"e3b","message":"refused: bad signature"}             (payload byte flipped after signing)
RECV {"type":"error","id":"e3c","message":"refused: bad signature"}             (signed by a different key)
RECV {"type":"error","id":"e4a","message":"refused: unsigned request"}          (plain frame on the keyed connection)
files: valid=yes forged=no other=no e4=no
audit sig_refused lines:
{"actor":"device","action":"sig_refused","detail":"refused: bad signature type=exec"}
{"actor":"device","action":"sig_refused","detail":"refused: bad signature type=exec"}
{"actor":"device","action":"sig_refused","detail":"refused: unsigned request type=exec"}
PASS: testE3
PASS: testE4
----- TEST F1/F2/F3: relay restart keeps pairing + pins; state file has no secrets -----
relay2 startup line: relay listening on 127.0.0.1:9109 (1 persisted link(s))
F1: pre-restart state exit 0, post-restart no-code state exit 0 (device=DEV-PC os=linux paused=false)
PASS: testF1
F2: wrong-key device state exit 124 (expect non-zero), same-key reconnect exit 0; relay2 mismatch lines: 6
PASS: testF2
state file keys: dict_keys(['device_pubkey', 'paired', 'client_pubkey', 'pairing_completed_pending'])
PASS: testF3            (greps for current pairing code + client secret + device secret in relay-state.json: all absent)
----- TEST E6: secret material absent from audit logs -----
audit leak check: clean
PASS: testE6            (plus: full suite log grepped for every stack's client/device secrets — clean)
================ SUMMARY: PASS=19 FAIL=0 ================
```

## Criteria mapping

- E1 PASS — test1 (signed hold -> signed approve -> run), plus
  tests 2-4 approval variants, all with signing on.
- E2 PASS — testE2a (keyless pair, no pin, unsigned exec runs) and
  testE2b (pin exists, keyless unsigned exec refused at the device,
  no side effect, sig_refused audited).
- E3 PASS — testE3 (valid signed frame runs; byte-flipped payload
  refused "bad signature"; different-key signature refused; neither
  forged command ran; sig_refused audited with inner type).
- E4 PASS — testE4 (plain unsigned exec on the paired keyed
  client's own connection refused "unsigned request").
- E5 PASS — tests 1-8 equivalents + pairing + rotation (test6) +
  re-pair replacement (test6c) + device TOFU (test6b): 19/19.
- E6 PASS — testE6 + F3 greps + suite-log grep: no secret key
  material in audit logs, the relay state file, CLI output, or the
  suite transcript. (Approval ids and pubkey fingerprints only.)
- F1 PASS — testF1 (relay killed and restarted with the same
  $RELAY_STATE: keyed client works with no re-pairing, device
  reconnects and answers).
- F2 PASS — testF2 (after restart, different-key device rejected:
  relay2 log carries its own "device pubkey mismatch" lines; the
  pinned device reconnects and answers).
- F3 PASS — testF3 (state file holds pubkeys + flags only; pairing
  code and both secrets absent under grep).

## Harness bug found and fixed during this run (honesty record)

Run 1 of the suite scored PASS=18 FAIL=1 with F1 marked PASS — but
run 1's F results were invalid: the harness launched relays via a
subshell that wrote the subshell's pid to relay.pid, so kills
missed the real relays, stack F's "restarted" relay died with
"Address already in use", and F1 silently talked to the original
relay. Fixed the harness (direct launches, real pids, output to a
file), re-ran everything: run 2 is the transcript above, with the
restarted relay's own startup line ("1 persisted link(s)") and its
own mismatch log lines as the F evidence. Run 1's other results
were unaffected (per-stack relays were fresh processes on distinct
ports; only inter-stack cleanup and the F restart were broken).

## NOT DONE (honest list)

- Desktop crate full compile on Windows: not run here (parent's
  pre-merge gate, as overnight). No desktop source changes in this
  slice.
- Device -> client frames are not signed (out of the spec's design:
  signing binds client -> device command frames; the device is the
  enforcement point).
- Relay pairing-rejection UX unchanged from overnight: a rejected
  client sees a connection reset, not a clean close frame.
