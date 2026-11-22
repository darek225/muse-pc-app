# Link Stability Evidence (2026-11-22)

Branch: agent/link-stability-20261122
Base: master 2dda5f0

## The incident

2026-11-21 ~19:37 ET: the PC app showed "connection error" for
~3 hours. Relay reported the device offline while (a) the app
process stayed alive, (b) the PC's HTTPS egress to the relay
answered in 0.15 s, (c) the app still held a TCP socket to
Cloudflare in Established state. It recovered only when Darek
restarted the app by hand. Darek's standing rule (2026-11-22):
a Muse PC disconnect is a BUG, never an expected event.

## Mechanism (verified in source before editing)

`app/crates/link-core/src/device.rs`, serve_once(), pre-fix:

```rust
while let Some(Ok(msg)) = stream.next().await {
    if let Message::Text(text) = msg {
        if let Ok(parsed) = serde_json::from_str::<Msg>(&text) {
            self.handle(parsed, &out_tx).await;
        }
    }
}
```

No outbound WebSocket pings, no read deadline, non-Text frames
ignored, stream errors swallowed by the same loop exit as a clean
close. On a half-open connection (path silently dead, TCP still
Established locally) `stream.next()` awaits forever, serve_once
never returns, and the reconnect loop in run() (2 s backoff) never
fires. That is the whole bug.

Relay check: cloud-relay's PairRoom DO marks the device offline
on webSocketClose/webSocketError and needs no change; the failure
was the device never noticing its own dead socket. Pre-flight
probe against production confirmed the Cloudflare edge answers
WebSocket protocol Pings with Pongs (~0.1 s) on a device socket,
and the DO's app-level {"type":"ping"} auto-response also works;
the fix relies on the protocol-level pair.

## The fix

link-core device connection loop only; wire protocol and relay
unchanged.

- serve_once splits the socket, shares the sink between the
  writer task and a new ping task behind a tokio Mutex.
- Ping task sends `Message::Ping` every `ping_interval_s`
  (default 25 s; MUSE_PING_INTERVAL_S, 0 = default).
- Read loop goes through a new `next_frame()` helper: every
  frame (Text, Pong, Ping, Binary) is liveness; Text dispatches;
  Close ends the session promptly; a stream error ends it with
  the error; silence past `read_deadline_s` (default 75 s;
  MUSE_READ_DEADLINE_S, 0 = default) ends it with
  `liveness: no frame from relay within Ns; assuming half-open
  connection`, which run() audits as link_error before
  reconnecting 2 s later.
- Constants justified in a comment at DeviceConfig: 25 s ping
  sits well inside typical middlebox idle timeouts; 75 s
  deadline tolerates two lost pongs and bounds a silent death
  to ~75 s instead of hours.
- DeviceConfig gains ping_interval_s / read_deadline_s; agent
  and desktop mains read the env knobs above.

## Regression evidence

Unit tests (link-core, `cargo test -p link-core --offline`):
20 passed, 0 failed. Five are new: constants relationship
(ping 20-30 s, deadline 60-90 s, deadline >= 2x ping),
deadline fires on a silent (pending) stream, Pong counts as
liveness then silence kills, Close ends promptly, Text
dispatches.

Integration: tests/protocol/run_tests_liveness.sh + freeze_proxy.py
(new). The proxy blackholes the device's first connection
exactly like the incident: sockets stay open, no FIN/RST, bytes
stop moving in both directions; later connections pass, so
recovery runs through the same proxy. Device under test ran
with ping 2 s / deadline 6 s. Result: PASS=4 FAIL=0.
- L1 baseline exec round-trips pre-freeze.
- L2 device re-registers 8.2 s after the freeze (6 s deadline
  + 2 s backoff + connect; the arithmetic is the mechanism).
- L3 audit.jsonl shows link_error containing "liveness" (the
  deadline fired; no lucky FIN was involved, the proxy sends
  none).
- L4 signed exec round-trips on the new connection.

Existing suites (branch binaries, this VM):
- phase3: PASS=30 FAIL=0.
- jobs: PASS=5 FAIL=0.
- input: flaky on this shared-CPU VM in the approval-gated
  checks, on BOTH branch and master. Branch runs: 12/13 (B3),
  12/13 (B3), 12/13 (T5), 13/13. Master control runs (same
  harness, unmodified binaries): 13/13, 11/13 (B1+B2), 13/13.
  In the failing branch runs the batch output JSON was correct
  and the agent never disconnected (one Connected, no liveness
  link_error): the failures are harness timing in the
  wait_approval/wait_exit polls under load, not the fix. A
  standalone manual B3 against branch binaries passes in
  0.92 s with exit 0.

## Windows build

GitHub Actions build-windows, workflow_dispatch on the branch:
run 44992859711, head bc23a8d, conclusion SUCCESS (workspace
compile gate + Tauri release bundle + NSIS installer). The
installer artifact is staged on the VM at
~/workspace/muse-pc-ops/linkfix-ci/Muse PC_0.1.0_x64-setup.exe
(3,603,391 bytes, SHA-256
24745fbe7237ea6c758bef60681aabdd65b5ae89ab1ccfc48ac609922ab0e78d).

## Deploy + soak

BLOCKED at the time of writing: the PC became unreachable
mid-task. Timeline (2026-11-22, UTC): link state/exec answered
normally at 06:0x; from ~06:10 every muse-link state/exec timed
out while the relay still reported device_online:true (a
hibernated socket not yet reaped - the incident's own signature
from the relay's side); a 30-try / 45-minute retry watch
(06:22-07:06) never got an answer; by ~07:07 the relay reported
device_online:false (socket reaped). Tailscale SSH via the 3130
tunnel also failed (proxy closed connection). No route to the
PC exists until it wakes or its network returns; Darek was off
the machine. A longer background watch is polling for its
return, and the deploy (replace
%LOCALAPPDATA%\Muse PC\muse-pc.exe with the fixed build,
relaunch via Start Muse PC Relay.cmd, verify state + exec from
the VM, then two presence checks over 30+ minutes) runs as soon
as it answers. Results will be appended here and committed.

## Deploy + soak addendum (2026-11-22, parent-verified)

- Deployed 2026-11-22 12:57 ET to DAREK225: CI installer (SHA-256 24745fbe7237ea6c758bef60681aabdd65b5ae89ab1ccfc48ac609922ab0e78d, hash re-verified on the PC after transfer), silent install exit 0, new exe 15,798,272 B, relaunched via a one-time interactive scheduled task (the PC runner has been dead since 2026-11-17). Deploy log on the PC: C:\Users\darek\muse-pc-jobs\deploy-linkfix.log.
- Post-deploy verification: `muse-link state` answered (device=DAREK225, paused=false), test exec returned hostname darek225.
- Soak: audit.jsonl shows a single link_connected at deploy (ts_ms 1795370258651) and ZERO link_error / link_connected events after it through 17:48 ET, ~4 h 50 min of continuous session on the fixed build. Soak PASS.
- Merged to master as dc62765 after deploy verification.
