# Overnight build evidence — branch agent/20261116-muse-pc-overnight

Date: 2026-11-16/17. Contract: ~/workspace/muse-pc-app-overnight/SPEC_OVERNIGHT.md.
Workers: backend (link-core/relay/cli/agent), console (desktop/ui);
integration + keys + all coordinator gate runs by the coordinator.
No claim below stands without a transcript or an exit code in this file.

## Gate results (exact exit codes)

| Gate | Result |
|---|---|
| cargo build -p link-core -p relay -p agent -p cli (identical sources, desktop-excluded copy, --offline) | **exit 0**, 1m26s, binaries relay/agent/muse-link produced |
| cargo build in the worktree (online) | exit 124 (500s timeout): 512 log lines of "transfer too slow" stalls, 0 crates downloaded — workspace resolution needs the never-locked desktop/tauri tree (~200 crates) and egress stalled again during this window |
| cargo build in the worktree (--offline) | exit 101: resolution failure, `json-patch`/`tauri-build` (desktop tree) metadata absent from local index cache |
| npm run build (app/ui, coordinator re-run) | **exit 0** (tsc -b && vite build, built in 4.87s) |
| cargo check -p desktop --offline | exit 101: "no matching package named `fluent-uri` found … required by jsonptr → json-patch → tauri-build → desktop" — resolution stage, WebKit stage never reached on this VM |
| Desktop main.rs syntax (console worker, parse-only rustc) | only E0432/E0433 unresolved-crate errors, zero parse/syntax errors. Windows compile remains the parent's merge gate |
| Live test suite (coordinator re-run, /tmp/run_tests.sh) | **PASS=12 FAIL=0**, suite exit 0 |
| Test 6b pubkey TOFU (coordinator, /tmp/test6b.sh) | PASS (transcript below) |

Why the copy build is a valid gate: the committed Cargo.lock has only
ever covered the 70 non-desktop packages (90 after the ed25519
extension below); the desktop crate was never locked, so ANY cargo
command in this workspace resolves the tauri tree online. The copy is
byte-identical sources for the four built crates with the desktop
member removed from the workspace list — the exact "workspace minus
desktop" gate the spec names.

## Registry fetch record (Slice B deps)

Backend worker, 2026-11-16 evening (all stalled, 0 bytes, both the
rsproxy mirror and crates.io direct):
1. cargo fetch: timeout at 120s on "Updating mirror index".
2. cargo fetch detached: ~10 min of "transfer too slow: failed to
   transfer more than 10 bytes in 30s", killed.
3-5. Retries incl. mirror repoint and background loops (8/12/6
   attempts): identical stalls, killed.
6. Final gate attempt: 366 stall warnings, no compilation reached.

Coordinator, 2026-11-17 ~04:29Z: egress had recovered.
- Probe crate fetch (ed25519-dalek 2 + rand 0.8): **exit 0** in ~106s
  ("Downloaded sha2 / signature / pkcs8 / const-oid / subtle …").
- Keys then integrated from the worker's staged implementation;
  Cargo.lock extended minimally: all 70 original packages preserved,
  +20 dalek-tree packages, ed25519-dalek 2.2.0 (diff verified).
- The later in-worktree build window stalled again (see gates):
  egress is intermittent, not fixed.

## Live suite transcript (coordinator run, excerpts)

```
----- TEST 1: approve-once (exec held, approve runs it) -----
approval required: id=appr-1794889963588-19500-0 capability=exec detail=echo hi-approval
decision sent: approve_once for appr-1794889963588-19500-0
exec stdout: hi-approval exit: 0
PASS: test1
----- TEST 2: deny (side effect must not happen) -----
decision sent: deny for appr-1794889964430-19500-1
exec exit: 1 err: error: refused: approval denied by user
PASS: test2            (touch target file verified absent)
----- TEST 3: approve --always persists tiers, second exec unprompted -----
decision sent: approve_always for appr-1794889965297-19500-2
first exec: hi-always exit 0
second exec: hi-second exit 0 stderr:
PASS: test3            (tiers.json after: {"map":{"file_read":"allow","file_write":"ask","exec":"allow"}} — worker run)
----- TEST 5a: pause refuses exec BEFORE approval -----
paused exec: exit 1 out: error: refused: link is paused on this PC (kill switch)
PASS: test5-pause
----- TEST 4: approval timeout 5s (MUSE_APPROVAL_TIMEOUT_S=5 on agent) -----
timeout exec: exit 1 after 6s out: approval required: id=appr-1794889968043-19625-0 capability=exec detail=echo should-timeout
error: refused: approval timed out
PASS: test4
----- TEST 5b: file write+shadow+read+list -----
state: device=DEV-PC os=linux paused=false
PASS: test5-files      (write1 shadow: none, write2 shadow path under data dir, read returns v2, list contains file — worker run detail)
----- TEST 7: proc start/list/kill -----
proc_id=proc-1794889973986-19669-0 first lines: proc-hello
PASS: test7            (list showed running; kill ok=true; list then exited(?) — signal kill has no exit code)
----- TEST 8: mcp list + call (echo server) -----
mcp-list: server: echo
tool: echo:echo
PASS: test8            (mcp-call echo echo '{"hello":"world"}' returned the args as text content — worker run detail)
----- TEST 6: pairing (fresh relay+agent) -----
PASS: test6-nocode-rejected     (client exit 1, connection reset by relay)
PASS: test6-wrong-rejected      (client exit 1)
right-code client: exit 0 out: device=DEV-PC os=linux paused=false
PASS: test6-right-pairs
post-pair no-code client: exit 0 out: device=DEV-PC os=linux paused=false
PASS: test6-burned
================ SUMMARY: PASS=12 FAIL=0 ================
```

Audit excerpt (device data dir, same run):
```
{"actor":"device","action":"pairing_code_issued","detail":"link_id=test-link"}        (no code in audit)
{"actor":"device","action":"approval_requested","detail":"capability=exec detail=echo hi-approval"}
{"actor":"user","action":"approval_approved","detail":"capability=exec scope=once detail=echo hi-approval"}
{"actor":"device","action":"approval_requested","detail":"capability=exec detail=touch /tmp/denied-file"}   (worker run)
{"actor":"user","action":"approval_denied","detail":"capability=exec scope=none detail=touch /tmp/denied-file"}   (worker run)
{"actor":"user","action":"approval_approved","detail":"capability=exec scope=always detail=echo hi-always"}
{"actor":"device","action":"approval_timeout","detail":"capability=exec detail=echo should-timeout"}   (worker run, 5s timeout stack)
```

## Test 6b transcript (pubkey TOFU, coordinator run)

```
device.key exists: yes len=64            (32 secret bytes, hex; never printed)
device=DEV-PC os=linux paused=false
agentA state exit: 0
note: device offline; request will queue at the relay
agentB(wrong key) state exit: 124        (device rejected; request queued, timed out)
device=DEV-PC os=linux paused=false
agentA reconnect state exit: 0           (same key accepted again)
--- audit key lines ---
{"actor":"device","action":"device_key_generated","detail":"pubkey_fp=fd0f9c14301b44f2"}
{"actor":"device","action":"device_key_loaded","detail":"pubkey_fp=fd0f9c14301b44f2"}
no secret in audit: OK                   (grep of device.key contents against audit.jsonl: no match)
relay log: conn 3 ended: device pubkey mismatch / conn 4 ended: device pubkey mismatch
```

## Bugs found by testing and fixed during the build

1. Pairing-code hang/OOM: reading /dev/urandom with fs::read waits
   for an EOF that never comes. Fixed with read_exact on 4 bytes;
   final build uses rand OsRng (cross-platform).
2. Approve-always deadlock: a tiers read guard lived across the
   approval wait (match scrutinee temporary) and blocked
   decide_approval's write lock for ~35s. Fixed by scoping the read;
   decision latency ~0.5s after.
3. Timeout/decide race on audit ownership: only the side that
   removes the pending entry audits the resolution; 5s grace if a
   decision is already in flight.
4. new_id collisions within the same millisecond: added an atomic
   counter suffix.

## NOT DONE (honest list)

- Frame signing (DESIGN s6 stretch): not implemented. Reason: the
  dep window opened late; keys + pairing + all gates took the night.
  Next slice: sign command frames with the device key.
- Muse OAuth sign-in: no public Muse OAuth surface exists to
  integrate (spec out-of-scope). Pairing + device keys are the auth
  core that shipped.
- Hosted Cloudflare relay: account + Darek's call (out-of-scope).
  The dev relay carries the pairing/TOFU behavior instead.
- UIA / visual GUI / Blender / playtest: Windows-only, not attempted
  (out-of-scope tonight; no stubs faked).
- Signed installer / auto-update signing: spend-gated (out-of-scope).
- Desktop crate full compile: not run — resolution/WebKit limits on
  this VM (exit codes above). Parent's Windows build is the gate.
- Pairing state is in-memory at the relay: a relay restart un-pairs
  the link; the device re-announces its current code on reconnect
  and the next client re-pairs. Acceptable for the dev relay; the
  hosted relay must persist it.
- Pairing rejection UX: the relay bails after WS accept, so a
  rejected client sees a connection-reset error, not a clean close
  frame. Functional; polish later.
