# Muse PC — Phase 1 build

Rust workspace implementing the link core from ../DESIGN.md.
The Tauri app (product) and the headless `agent` (dev harness) share
`link-core`; the wire protocol is identical either way.

## Crates

- `link-core` — protocol, permission tiers (enforced here, A10),
  device audit log (JSONL), streaming exec, file services with
  shadow copies on write (A5), link state + kill switch.
- `relay` — dev relay: routes per link_id, store-and-forward queue
  while the device is offline. Production relay is Cloudflare
  Worker + Durable Objects, same protocol (M3).
- `agent` — headless device: connects to the relay, gates every
  request on pause + tiers, executes, streams, audits on-device.
- `cli` (`muse-link`) — agent-side client: exec / read / write /
  list / state / pause / resume.

## Dev loop (verified 2026-11-16)

```sh
RELAY_TOKEN=local-test-token ./target/debug/relay &
MUSE_AGENT_DATA=$PWD/dev-data ./target/debug/agent &
export MUSE_RELAY_URL=ws://127.0.0.1:8787 MUSE_LINK_ID=dev-link MUSE_LINK_TOKEN=local-test-token
./target/debug/muse-link state
./target/debug/muse-link exec 'echo hello from the device'
```

The relay refuses to start without `RELAY_TOKEN`, and the agent and
CLI refuse to run without `MUSE_LINK_TOKEN`: there is no default
token anywhere. Pick any strong value, as long as all three agree.

Device tiers live at `$MUSE_AGENT_DATA/tiers.json`
(`{"map":{"exec":"allow","file_read":"allow","file_write":"allow"}}`);
absent the file, product defaults apply (reads allowed, exec and
writes Ask, which the headless harness refuses until a console
exists). Auth is a dev pairing token; production is OAuth +
Ed25519 device keys (M9).

## Build note (this VM)

crates.io downloads stall at 0 bytes through the VM egress proxy;
`.cargo/config.toml` routes the registry through the rsproxy
sparse mirror, which works. Do not remove it on this machine.

## Verified (Phase 1 milestone 1, 2026-11-16)

State query; Ask-tier refusal; streaming exec; exit-code
propagation; file write + shadow copy + read + list; pause
refusing exec at the device core; resume; full device audit trail
including refusals.

## Verified (Phase 1 milestone 2, 2026-11-16)

- The device runtime lives in link-core (`device.rs`); the agent
  and the Tauri app run the same code. Regression loop re-passed
  after the refactor.
- Signal console (ui/, React + Vite) builds clean and is wired to
  live device events: link state, job ticket with streaming
  output, record feed, kill-switch toggle.
- Windows build on the target PC (Rust 1.100, VS Build Tools
  2026): `muse-pc.exe` (release 10.7 MB), relay, agent, CLI all
  compile. The full loop re-verified on Windows: state, streaming
  exec through cmd, pause refusing exec, resume, audit log.
- NSIS installer produced on the PC:
  `target/release/bundle/nsis/Muse PC_0.1.0_x64-setup.exe`
  (2.3 MB). Unsigned dev build; signing is a Phase 4 concern.
- This VM cannot build the Linux shell (a patched libzstd blocks
  the WebKit dev packages); Windows is the build target anyway.
- Repo: github.com/darek225/muse-pc-app (private). The PC cannot
  clone private repos inside an SSH session (credential manager
  cannot prompt); transfer a `git archive` zip over scp instead.

## Verified (overnight build, 2026-11-16/17, branch agent/20261116-muse-pc-overnight)

Full transcripts: OVERNIGHT_EVIDENCE.md in the repo root.

- Slice A approvals: Ask-tier requests create a relay-level approval
  and wait (per-request spawned task; the socket loop never blocks).
  CLI prints the approval id and decides from a second connection
  (`approve` / `approve --always` / `deny`); approve-always persists
  tiers.json; timeout (MUSE_APPROVAL_TIMEOUT_S, default 120) refuses
  and audits. Desktop exposes the same registry via
  pending_approvals/decide_approval; the Signal console renders the
  authorization slip. Suite: approve-once, deny (no side effect),
  approve-always + unprompted second run, 5s timeout, pause-before-
  approval, file regression — 12/12 with pairing/proc/MCP below.
- Slice B auth: Ed25519 device keypair generated at first run
  (data_dir/device.key, secret never logged/audited; audit carries
  the pubkey fingerprint only), pubkey announced in Hello, relay
  TOFU (a different key for a paired link is rejected:
  "device pubkey mismatch"). 6-digit pairing code in
  data_dir/pairing.json + device event; first client must present it
  (MUSE_PAIRING_CODE), relay burns it once paired. Dev token still
  required underneath. Frame signing: NOT DONE (stretch, see
  evidence). Muse OAuth: NOT DONE (no public surface).
- Slice C console: tiers panel wired (get_tiers/set_tier, persisted),
  devices panel shows this device truthfully, center panel embeds
  https://muse.ai in an iframe with a plain fallback note if the
  frame is refused. UI build exit 0.
- Slice D: proc_start/list/kill (Exec tier, streaming, kill-after
  timeout) and a basic MCP host (mcp_servers.json, stdio JSON-RPC,
  initialize handshake, lazy per-server processes) with CLI
  proc-*/mcp-* subcommands; echo-server smoke test passed.

Build note: the committed Cargo.lock covers the non-desktop crates
(90 packages after the ed25519 extension). In-worktree cargo builds
still resolve the desktop/tauri tree online, which this VM's egress
proxy stalls intermittently; the gate build was run on identical
sources in a desktop-excluded copy (--offline, exit 0). Windows
compile of the desktop crate remains the merge gate.

## Verified (signing build, 2026-11-17, branch agent/20261117-muse-pc-signing)

Full transcripts: SIGNING_EVIDENCE.md in the repo root.

- Slice E frame signing (DESIGN s6): muse-link loads/creates an
  Ed25519 client keypair ($MUSE_CLIENT_KEY, default
  ~/.muse-pc/client.key; secret never printed), announces the
  pubkey in its Hello, and the relay pins it when pairing completes
  (TOFU at pairing). Every post-Hello request frame (exec, files,
  state, set_paused, approval_decision, proc, mcp) travels in a
  `signed { payload, sig }` envelope; the device verifies against
  the pin (delivered by the relay's `client_key` frame, re-sent on
  every device hello before queued requests flush) and refuses
  unsigned / bad-signature requests with a `sig_refused` audit
  record. Pre-pin, unsigned requests behave as before. The device
  rotates its pairing code after every completed pairing
  (`pairing_completed` -> fresh code + pairing.json + a
  `pairing_code` announcement the relay adopts, never forwards);
  re-pairing with the current rotated code replaces the pin.
- Slice F relay persistence: trust state (device pubkey pin,
  paired flag, client key pin, pending-rotation flag) persists to
  $RELAY_STATE (default ./relay-state.json) on every mutation and
  loads at startup; pubkeys + flags only, never codes or secrets.
  The queue stays in-memory.
- Live suite: 19/19 — the overnight 12 (approvals, pause, files,
  proc, MCP, pairing, device TOFU) updated for signing, plus
  rotation + pin replacement, keyless-pair / keyless-refused,
  forgery (tampered payload, wrong key), unsigned-on-keyed-
  connection, relay-restart persistence (F1-F3), and secret-leak
  greps (E6).
