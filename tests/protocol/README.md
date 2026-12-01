# Protocol test suites

End-to-end suites for the Muse PC link protocol: they run the
real `relay`, `agent`, and `muse-link` binaries against each other
over WebSockets and assert the wire behavior the product slices
were gated on (approvals, pairing, frame signing, relay
persistence, long-job supervision, GUI tiers, window ops, the
Cloudflare relay, and production WSS). These suites were
reconstructed into the repo on 2026-11-20 after the only copies,
kept in a scratch directory, were lost to a storage cleanup.
**Rule: gates for future slices run from a clean clone of this
repo. Nothing operational lives only in scratch dirs.**

## Building the binaries

The suites need three binaries in one directory: `relay`,
`agent`, `muse-link`. Build them from a desktop-excluded scratch
copy of `app/` (the Tauri desktop crate does not build on this
Linux VM; the suites exercise link-core, relay, agent, and cli
only):

```sh
cp -r app /path/to/scratch/app-copy
# copy the rsproxy cargo mirror config into the scratch copy
# (app/.cargo/config.toml in a working checkout; it is a local,
# untracked file that points cargo at the rsproxy mirror)
mkdir -p /path/to/scratch/app-copy/.cargo
cp app/.cargo/config.toml /path/to/scratch/app-copy/.cargo/
# drop the desktop crate from the workspace members
# (Cargo.toml: members = ["crates/link-core", "crates/relay",
#  "crates/agent", "crates/cli"])
cargo build --offline        # in the scratch copy
export BIN=/path/to/scratch/app-copy/target/debug
```

Unit tests for the protocol core: `cargo test -p link-core
--offline` in the same scratch copy (15 tests).

## Running the suites

Every suite prints one `PASS:`/`FAIL:` line per check and a final
`================ SUMMARY: PASS=<n> FAIL=<n> ================`
line; the exit code is the FAIL count. Every suite starts its own
relay+agent stacks on its own ports with fresh temp dirs, waits
for the agent's `Connected` event before pairing (required: a
client that races the device's first hello is rejected), and
cleans up its processes on exit.

| Suite | Command | Env | Proves |
|---|---|---|---|
| Phase 3 (30) | `BIN=$BIN bash run_tests_phase3.sh` | `MUSE_LINK_ID` (default `dev-link`) | Signed approvals, pause, files+shadow, proc basics, MCP, pairing/rotation/TOFU, signing gates, relay persistence, audit secret hygiene, GUI tiers on Linux, pairing-race Q1/Q3 |
| Input (13) | `BIN=$BIN bash run_tests_input.sh` | same | uia_action/raw input gating order, typed-text secrecy, pause/never/allow tiers, offline queue flush, input_batch single-approval + stop-on-error + caps |
| Jobs (5) | `BIN=$BIN bash run_tests_jobs.sh` | same | Long-job tail/list/write semantics (J1-J4) and proc-kill process-tree termination (J5) |
| Jobs stress (1) | `BIN=$BIN bash run_tests_jobs_stress.sh` | same | J4 tail completeness 10/10 immediately after ProcDone (EOF-gating invariant) |
| Windows (6) | `BIN=$BIN bash run_tests_windows.sh` | same | Window ops Linux contract: gating, audit descriptors, clean platform errors, help |
| WSS (5) | `BIN=$BIN MUSE_RELAY_URL=wss bash run_tests_wss.sh` | `MUSE_RELAY_URL` must be a `wss://` URL; the value `wss` selects the production relay | Live pairing + signed exec against the production Cloudflare relay; no rustls CryptoProvider panic |
| CF (21) | `bash run_tests_cf.sh` | Node + npm (installs `cloud-relay/` deps if missing) | The Cloudflare Worker relay suite in `cloud-relay/tests/run.mjs` against local `wrangler dev`: pairing, TOFU, queueing, restart + pairing-code persistence (incl. rotated-code persistence, C5) |
| API (15) | `BIN=$BIN bash run_tests_api.sh` | agent runs with shortened first-frame windows | Local agent-API: bind/auth, batches, escalation, depth routing, audit hygiene, B2 per-depth first-frame windows (A12/A13) |
| Hardening (12) | `BIN=$BIN bash run_tests_hardening.sh` | — | 2026-11-30 hardening pass: B1 UTF-16 device reads, B3 CLI arg misuse + stdin write, B4 bad_signature vs device_offline error classes, F1 `muse-link health` + device connection log |

The WSS suite is env-gated: with `MUSE_RELAY_URL` unset or not a
`wss://` URL it prints five `SKIP:` lines, a SKIPPED note, and a
zero summary, and exits 0.

## Files

- `raw.js` — raw-protocol WebSocket client helper (Node built-ins
  only: global WebSocket + `node:crypto` Ed25519). Used for the
  keyless/tampered/wrong-key/pre-device cases the CLI cannot
  express. Its header comment documents the CLI modes.
- `echo-mcp.js` — trivial stdio MCP echo server used by phase3
  test8 (the agent data dir's `mcp_servers.json` points at it).
