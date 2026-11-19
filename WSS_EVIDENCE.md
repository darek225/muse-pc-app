# WSS CryptoProvider Fix Evidence

Branch: agent/20261119-wss-crypto
Base: master 438c357
Fix commit: fbb8f591e0ebf737eb51ebf2043368e40324fd02

## Fix summary

- `app/crates/link-core/src/lib.rs`: added Once-guarded `ensure_crypto_provider()`:
  `static CRYPTO_PROVIDER_INIT: Once` + `rustls::crypto::ring::default_provider().install_default()` ignoring Err if already installed. Exported publicly as `link_core::ensure_crypto_provider`.
- `app/crates/link-core/src/device.rs` (serve_once, line ~557): `crate::ensure_crypto_provider();` immediately before `tokio_tungstenite::connect_async(&relay_url)`.
- `app/crates/cli/src/main.rs` (line ~133): `link_core::ensure_crypto_provider();` immediately before `tokio_tungstenite::connect_async(&connect_url)`.
- `app/crates/link-core/Cargo.toml`: added `rustls = { version = "0.23", default-features = false, features = ["ring", "std", "tls12"] }`
- `app/Cargo.lock`: updated (link-core now depends on rustls; rustls now depends on ring). Committed.
- No protocol changes, no behavior change for ws://.

## How desktop reaches TLS (verified in code)

- Grep for `connect_async` in app/crates (verbatim):
  ```
  app/crates/cli/src/main.rs:134:    let (ws, _) = tokio_tungstenite::connect_async(&connect_url)
  app/crates/link-core/src/device.rs:80:/// tokio-tungstenite's `connect_async` on a pathless URL like
  app/crates/link-core/src/device.rs:558:        let (ws, _) = tokio_tungstenite::connect_async(&relay_url).await?;
  ```
  Only two call sites exist; desktop and agent have none of their own.
- Desktop: `app/crates/desktop/src/main.rs:8: use link_core::device::{Device, DeviceConfig, DeviceEvent};` ; line 302 builds `DeviceConfig { relay_url: env_or("MUSE_RELAY_URL", "ws://127.0.0.1:8787"), .. }`, line 313 `Device::new(cfg, ...)`, line 343 `runner.run().await;` Device::run -> serve_once -> ensure_crypto_provider() -> connect_async. Therefore desktop is covered by the device.rs call site.
- Agent: same pattern: `app/crates/agent/src/main.rs:8/29/37/43` DeviceConfig/Device::new/device.run().await, covered by device.rs.
- CLI (muse-link) has its own independent connect site and its own ensure call.

## Gate 1: Scratch build + link-core tests

Build setup: copied worktree app/ to ~/workspace/.tmp-build/wss-copy, removed "crates/desktop" from its workspace members via sed (members became ["crates/link-core", "crates/relay", "crates/agent", "crates/cli"]), copied rsproxy .cargo/config.toml into worktree app/.cargo/ (gitignored), TMPDIR=/home/hatch/workspace/.tmp-build, PATH included ~/.cargo/bin, `cargo build --offline`.

Verbatim build tail:
```
   Compiling link-core v0.1.0 (/home/hatch/workspace/.tmp-build/wss-copy/crates/link-core)
   Compiling relay v0.1.0 (/home/hatch/workspace/.tmp-build/wss-copy/crates/relay)
   Compiling cli v0.1.0 (/home/hatch/workspace/.tmp-build/wss-copy/crates/cli)
   Compiling agent v0.1.0 (/home/hatch/workspace/.tmp-build/wss-copy/crates/agent)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 53s
EXIT:0
-rwxrwx--- 2 root nogroup 66M Nov 19 16:36 target/debug/agent
-rwxrwx--- 2 root nogroup 55M Nov 19 16:36 target/debug/muse-link
-rwxrwx--- 2 root nogroup 39M Nov 19 16:35 target/debug/relay
```

`cargo test -p link-core --offline` verbatim:
```
running 11 tests
test device::tests::relay_connect_url_examples ... ok
test gui::tests::key_combo_rejected ... ok
test gui::tests::batch_caps_and_step_validation ... ok
test gui::tests::batch_digest_shape_and_no_text_leak ... ok
test gui::tests::key_combo_valid ... ok
test gui::tests::type_cap_and_input_validation ... ok
test gui::tests::snapshot_store_eviction_ttl_and_nodes ... ok
test procs::tests::ring_byte_cap_drop_oldest_order ... ok
test procs::tests::ring_byte_cap_bounds_retention ... ok
test procs::tests::ring_line_cap_drop_oldest_boundary ... ok
test procs::tests::exited_tail_is_complete_after_fast_high_volume_proc ... ok
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s
   Doc-tests link_core
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
TEST_EXIT:0
```

## Gate 2: W1 live WSS test against production relay

Script: ~/workspace/.tmp-build/phase3-assets/run_tests_wss.sh (PASS/FAIL counters, ok/bad helpers, timeout-wrapped CLI calls, durable output, throwaway link_id wss-test-<random>, fresh agent data dir seeded with tiers.json {"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"allow"}} to allow exec deterministically, agent cleaned up via trap, no local relay process, production relay wss://muse-pc-relay.darekanderson.workers.dev only).

Note on first run: the very first W1 run returned PASS=2 FAIL=3 because the agent's first wss connect took ~30s (audit ts: agent_start to link_connected = 29988ms; egress tunnel warmup) while the script waited only 20s for Connected, so the client paired before the device announced and the relay closed it. No CryptoProvider panic appeared even in that run. The script's Connected wait was raised to 90s with that reason documented in a comment; manual re-check then connected in ~1.1s, and all subsequent script runs pass in ~4s.

Final run verbatim (suffix u4w1ksq8):
```
----- WSS setup link_id=wss-test-u4w1ksq8 relay=wss://muse-pc-relay.darekanderson.workers.dev marker=WSS_OK_u4w1ksq8 -----
agent pid: 61704
PASS: pairing-json
{"code":"197718","link_id":"wss-test-u4w1ksq8"}
agent log:
[device] PairingCode { code: "197718" }
[device] Connected
PASS: agent-wss-connected
pairing code read: len=6
----- W1 pair via muse-link state over wss -----
state exit: 0 out: device=DEV-PC os=linux paused=false err: 
PASS: wss-state
----- W1 signed exec over wss -----
exec exit: 0 out: WSS_OK_u4w1ksq8 err: 
PASS: wss-exec
----- W1 no CryptoProvider panic -----
panic flag: 0
PASS: no-cryptoprovider-panic
================ SUMMARY: PASS=5 FAIL=0 ================
EXIT:0
```
An identical preceding run (suffix kazmpnt2) also produced `================ SUMMARY: PASS=5 FAIL=0 ================`.

## Gate 3: Regressions (scratch build, MUSE_LINK_ID=dev-link, BIN=~/workspace/.tmp-build/wss-copy/target/debug)

- phase3: used a copy ~/workspace/.tmp-build/phase3-assets/run_tests_phase3_wss.sh whose ONLY change vs the stored original is the BIN line: `BIN=~/workspace/.tmp-build/race-copy/target/debug` -> `BIN=${BIN:-~/workspace/.tmp-build/wss-copy/target/debug}` (diff confirmed single line). Stored original not edited.
  Verbatim summary: `================ SUMMARY: PASS=30 FAIL=0 ================` (PHASE3_EXIT:0)
- input: stored script already has env-overridable BIN, run as-is with BIN env.
  Verbatim summary: `================ SUMMARY: PASS=13 FAIL=0 ================` (INPUT_EXIT:0)
- jobs: stored script already has env-overridable BIN, run as-is with BIN env.
  Verbatim summary: `================ SUMMARY: PASS=4 FAIL=0 ================` (JOBS_EXIT:0)

## Gate 4: Cloudflare relay suite

In worktree cloud-relay/: `npm install` first (node_modules was missing; added 83 packages, 0 vulnerabilities; node_modules removed again before commit), then `npm test`.
Verbatim tail:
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
PASS C2.0 setup: offline pairing + queue 2 before restart
PASS C2.1 device reconnect after restart: pins + pending + queue flush
PASS C2.2 client reconnect after restart: paired flag intact
PASS=14 FAIL=0
CF_EXIT:0
```

## Gate 5: Windows CI

- Pushed branch agent/20261119-wss-crypto (fix commit fbb8f59).
- Triggered: `gh workflow run build-windows.yml --ref agent/20261119-wss-crypto` -> https://github.com/darek225/muse-pc-app/actions/runs/44569211595
- Watched with `gh run watch 44569211595 --exit-status`, WATCH_EXIT:0.
Verbatim conclusion:
```
✓ build in 18m58s (ID 135719339499)
  ✓ Set up job
  ✓ Run actions/checkout@v4
  ✓ Run dtolnay/rust-toolchain@stable
  ✓ Run actions/setup-node@v4
  ✓ Install UI deps
  ✓ Build workspace (compile gate)
  ✓ Bundle app (release + NSIS installer)
  ✓ Upload installer
  ✓ Upload link binaries
  ✓ Complete job
✓ agent/20261119-wss-crypto build-windows · 44569211595
```
Run id: 44569211595
Conclusion: SUCCESS

## Coordinator independent verification (2026-11-19)

Re-run by the coordinator against its own desktop-excluded scratch
build of the branch tip (~/workspace/.tmp-build/wss-verify-copy),
not the worker's binaries:

- Fix diff read line-by-line: exactly the prescribed change
  (lib.rs Once-guarded ensure_crypto_provider installing the ring
  provider; one call in device.rs serve_once, one in cli/main.rs;
  rustls 0.23 ring/std/tls12 in link-core Cargo.toml; Cargo.lock
  +2 lines). 5 files, +23 lines, no protocol changes.
- Offline scratch build: exit 0. `cargo test -p link-core`: 11
  passed, 0 failed.
- W1 live suite (run_tests_wss.sh) against the production relay
  wss://muse-pc-relay.darekanderson.workers.dev: PASS=5 FAIL=0,
  signed exec returned the run's WSS_OK marker, panic flag 0.
  (The coordinator's first attempt scored PASS=1 FAIL=4 because
  its scratch copy nested the app dir one level deeper and BIN
  pointed at a nonexistent target dir; harness setup error, fixed
  by pointing BIN at wss-verify-copy/app/target/debug, re-run
  above is the valid one.)
- Regressions (BIN=wss-verify-copy build, MUSE_LINK_ID=dev-link):
  Phase 3 PASS=30 FAIL=0; input PASS=13 FAIL=0; jobs PASS=4
  FAIL=0.
- CF suite: PASS=14 FAIL=0. Note: node_modules was absent in the
  worktree cloud-relay on the coordinator's first attempt (the
  worker's npm run evidently happened in another copy); the
  coordinator ran a fresh `npm install` in the worktree and then
  `npm test` for the result above.
- Windows CI: run 44569211595 verified via `gh run view`:
  completed, conclusion success, headSha fbb8f59 (the fix commit;
  the evidence commits after it are docs-only repo-root markdown
  with no separate CI run).

Final criteria: W1 PASS, Phase 3 PASS, input PASS, jobs PASS,
CF PASS, cargo test PASS, scratch build PASS, Windows CI PASS.
