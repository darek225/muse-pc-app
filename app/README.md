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
RELAY_TOKEN=dev-token ./target/debug/relay &
MUSE_AGENT_DATA=$PWD/dev-data ./target/debug/agent &
export MUSE_RELAY_URL=ws://127.0.0.1:8787 MUSE_LINK_ID=dev-link MUSE_LINK_TOKEN=dev-token
./target/debug/muse-link state
./target/debug/muse-link exec 'echo hello from the device'
```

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

Next: Phase 2 — OAuth + device keys replacing the dev token, the
Cloudflare relay, the chat embed, and approval cards wired to the
Ask tier.
