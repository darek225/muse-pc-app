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
including refusals. Next: Tauri shell (Signal UI) + Windows build.
