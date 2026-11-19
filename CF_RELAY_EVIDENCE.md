# CF Relay Evidence — SPEC_CF_RELAY (branch agent/20261118-cf-relay)

Coordinator-verified 2026-11-18. Base master 2e437dd. Commits:
e0bcc9a (spec), c221d53 (client slice), 9e8a098 (cloud-relay),
6a3bec3 (relay URL fix). The Rust relay crate is untouched; no
wire-protocol changes.

## C1 — Protocol suite against `wrangler dev`: PASS

Suite: `cloud-relay/tests/run.mjs` (node + ws; spawns wrangler dev
itself on port 8791 with a temp persist dir). Coordinator re-ran
`npm test` independently after the worker's run; identical result,
exit 0:

```
PASS C1.1 token rejection
PASS C1.2 device TOFU pin + mismatch rejection
PASS C1.3 pairing happy path
PASS C1.4 wrong-code rejection
PASS C1.5 unpaired-no-code rejection
PASS C1.6 code burn + re-pair pin replacement
PASS C1.7 pairing_completed_pending
PASS C1.8 queue + flush order
PASS C1.9 queue cap 100 drop-oldest
PASS C1.10 spoofed relay-only frames dropped
PASS C1.11 device broadcast to 2 clients
PASS=14 FAIL=0   (includes C2 lines below)
```

Coverage notes: C1.3 asserts the live-pair frame order at the
device (pairing_completed THEN client_key); C1.7/C1.8 assert the
device-reconnect order (client_key THEN pairing_completed, queued
requests last); C1.9 asserts exactly 100 frames flush, first q5,
last q104.

## C2 — State survives DO restart: PASS

Same suite, phase 2: wrangler dev killed and restarted against the
same persist dir (local SQLite DO storage). C2.0 set up an offline
pairing + 2 queued exec frames before the restart.

```
PASS C2.0 setup: offline pairing + queue 2 before restart
PASS C2.1 device reconnect after restart: pins + pending + queue flush
PASS C2.2 client reconnect after restart: paired flag intact
```

## C3 — Rust workspace builds with wss; real CLI smoke: PASS

- Workspace Cargo.toml: tokio-tungstenite gains
  `rustls-tls-webpki-roots`. Cargo.lock gained ring 0.17.14,
  rustls 0.23.46, rustls-pki-types 1.16.0, rustls-webpki 0.103.17,
  tokio-rustls 0.26.6, untrusted 0.9.0, webpki-roots 0.26.11 +
  1.0.12; link-core gains direct dep sha2 0.10 (already in lock).
- Desktop-excluded scratch build (~/workspace/.tmp-build/cf-copy):
  `cargo build` exit 0. UI `npx tsc --noEmit` exit 0.
- Unit test: `cargo test -p link-core` exit 0
  (device::tests::relay_connect_url_examples ok).
- Live smoke with the REAL muse-link CLI + REAL agent against
  wrangler dev (~/workspace/.tmp-build/cf-assets/run_cf_smoke.sh),
  coordinator-run:

```
PASS: C3.1 CLI pair via wrangler dev        (state: device=DEV-PC os=linux paused=false)
PASS: C3.2 signed exec round trip via CF relay   (stdout: cf-smoke-ok)
PASS: C3.3 derived link_id shape link-<16hex>    (pairing.json link_id link-d8041e3b383ee1fb)
PASS: C3.4 CLI pair on derived link_id
PASS: C3.5 signed exec on derived link_id        (stdout: cf-derived-ok)
PASS=5 FAIL=0
```

- Windows CI on the branch: run 44422333063 (workflow_dispatch),
  SUCCESS (gh run watch --exit-status -> CI_EXIT=0).

### Incident found by the first smoke run (fixed, 6a3bec3)

First smoke run scored PASS=1 FAIL=4: every Rust-client connect
got HTTP 400 from workerd while node/curl clients connected fine.
Packet capture of the tungstenite handshake showed the request
line `GET ?link=dev-link HTTP/1.1`: for a pathless URL,
tokio-tungstenite emits a request target with no leading "/",
which strict HTTP servers (workerd, and by extension the
Cloudflare edge) reject; the lenient Rust relay had hidden this.
Fix: shared `link_core::device::relay_connect_url` normalizes the
URL (ensures a "/" path before the query) in both the device and
CLI connect paths, with unit tests for five URL shapes. Re-run:
PASS=5 FAIL=0 (above). This bug would have broken the production
wss endpoint too; the local Rust relay could never have caught it.

## C4 — Free-tier discipline (code inspection): PASS

cloud-relay/src/index.ts:
- Hibernation API: `this.ctx.acceptWebSocket(server)` (line 160);
  no `state.accept` anywhere. Per-socket role/stage via
  serializeAttachment ({stage, linkId, role}).
- Auto-response: `ctx.setWebSocketAutoResponse(new
  WebSocketRequestResponsePair('{"type":"ping"}',
  '{"type":"pong"}'))` in the constructor (line 58), so idle
  keepalives do not wake the DO.
- Storage writes only on trust mutation or offline queueing:
  saveState() is called only when the dirty flag was set
  (lines 265, 310); queue INSERT occurs only in the
  device-offline request branch (line 353) with the cap-100 trim
  (line 355); queue DELETE is the flush on device hello (line 260).
- Pairing code is an in-memory field only (line 62 init), never
  written to storage, matching the Rust relay (codes never
  persisted).

## C5 — Deploy dry-run + wrangler.toml: PASS

Coordinator-run `npx wrangler deploy --dry-run` (wrangler
4.165.0): exit 0. Excerpt:

```
Total Upload: 9.97 KiB / gzip: 2.78 KiB
Your Worker has access to the following bindings:
env.PAIR_ROOM (PairRoom)      Durable Object
--dry-run: exiting now.
```

wrangler.toml declares the PAIR_ROOM binding and the SQLite
migration: [[migrations]] tag "v1",
new_sqlite_classes = ["PairRoom"].

## Divergences and notes

1. Pairing code lifetime: the expected code lives only in DO
   memory. If the DO is evicted while a device socket hibernates,
   the code is lost until the device reconnects and re-announces
   (its hello always carries the current code). This matches the
   Rust relay's restart semantics (codes are never persisted, by
   spec); the only difference is the trigger (eviction vs process
   restart).
2. Device replacement: a new device hello closes the previous
   device socket. The Rust relay silently replaced the sender;
   single-device behavior is identical.
3. Local wrangler dev quirk: a client-initiated ws.close()
   handshake against local workerd did not complete promptly in
   tests; the suite simulates going offline with terminate() plus
   a settle delay. Server-side socket removal works correctly.
4. Production deploy + PC switch-over are out of scope here
   (parent step; wrangler login is Darek's OAuth click). The
   workers.dev address will be wss://muse-pc-relay.<subdomain>.
   workers.dev once deployed.

## Test assets

- cloud-relay/tests/run.mjs (committed, C1+C2 suite)
- ~/workspace/.tmp-build/cf-assets/run_cf_smoke.sh (C3 smoke)
- ~/workspace/.tmp-build/cf-copy (desktop-excluded build copy)
