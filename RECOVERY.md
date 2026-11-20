# Recovery

Operator recovery procedures for Muse PC. This file contains NO
secrets: no key material, no pairing codes, no tokens. If it would
hurt to lose, it is either committed in this repo or described
here — never left only in a scratch directory.

## 1. Device state on the PC

The device (the Tauri app / agent) keeps its state in its app-data
dir. On Windows: `%APPDATA%/com.muse.pc/link/`.

- `device.key` — the device's Ed25519 secret key (hex). Its
  pubkey is the device identity the relay pins (TOFU) and the
  source of the derived link_id. **Losing `device.key` = a new
  device identity**: the relay will reject the new key for the old
  link (pubkey mismatch). Recovery is to re-pair every client and,
  if the old link_id is abandoned, use the new derived link_id.
  There is no way to regenerate the same key.
- `pairing.json` — `{"code", "link_id"}`: the device's CURRENT
  6-digit pairing code. It rotates after every completed pairing.
  Read the current code here (or in the console's Devices panel)
  whenever a client needs to pair or re-pair.
- `tiers.json` — `{"map": {...}}`: per-capability permission tiers
  (`exec`, `file_read`, `file_write`, `gui` → `allow`/`ask`/
  `never`). Safe to edit while the app is stopped; it is re-read
  at startup and rewritten when a tier changes (e.g. approve
  --always).
- `audit.jsonl` — append-only audit log (actors, actions,
  descriptor-only details; never file contents, typed text, image
  data, or key material).
- `chat-pane.log` — console/chat pane diagnostics.
- Also in the data dir: `shadow/` (pre-write backups of files the
  link overwrote) and `mcp_servers.json` (configured MCP servers).

Back up the whole app-data dir to keep device identity, tiers,
and audit history. Restoring `device.key` + `pairing.json` onto a
reinstalled app preserves the device's identity and link.

## 2. Client key and re-pairing after losing it

The `muse-link` CLI holds an Ed25519 client key at
`$MUSE_CLIENT_KEY` (default `~/.muse-pc/client.key`): 32 secret
bytes as hex. Never commit it (`.gitignore` covers `*.key`).

If the client key is lost:

1. Delete nothing on the device. The device keeps its identity,
   tiers, and audit; only the client pin is replaced.
2. Run any client command (e.g. `muse-link state`). The CLI
   self-generates a fresh key file at `$MUSE_CLIENT_KEY` on first
   run.
3. Re-pair with the device's CURRENT code: read it from the
   device's `pairing.json` or the console Devices panel, then run
   any client command with `MUSE_PAIRING_CODE=<code>` in the
   environment (plus the usual `MUSE_RELAY_URL` / `MUSE_LINK_ID`).
   Pairing replaces the pinned client key on the device and the
   relay, and the device rotates its pairing code afterwards —
   re-read `pairing.json` for the next pairing.

Frames signed by the lost key are refused (`bad signature`) from
the moment the new pairing completes.

## 3. Cloudflare relay redeploy

The production relay is the Worker + PairRoom Durable Object in
`cloud-relay/` (worker name `muse-pc-relay`, reached at
`wss://muse-pc-relay.<account-subdomain>.workers.dev`).

```sh
cd cloud-relay
npx wrangler deploy
```

`wrangler login` is an interactive OAuth flow and must be done by
a human on a machine logged into the owner's personal Cloudflare
account. Relay trust state (device pubkey pin, paired flag,
pinned client key, persisted pairing code) lives in the Durable
Object's SQLite storage, not in the Worker code: redeploys keep
it, and no re-pairing is needed after a redeploy. Verify a deploy
with `tests/protocol/run_tests_cf.sh` (local) and the W1 gate
(`MUSE_RELAY_URL=wss bash tests/protocol/run_tests_wss.sh`).

## 4. Windows app rebuild / reinstall

`.github/workflows/build-windows.yml` builds the full workspace
on a Windows runner and produces, as CI artifacts, the NSIS
installer plus the link binaries (`agent`, `relay`, `muse-link`).
Download the artifacts from the workflow run for the commit you
want, run the installer over the top of the existing install.
Device state lives in the app-data dir (section 1), not in the
install dir, so it survives reinstalls and upgrades.

## 5. The durable-assets rule

Nothing operational lives only in scratch dirs. Scratch build
trees (the VM's temp-build scratch area) are pruned by storage
cleanups without warning — on 2026-11-20 that pruning destroyed
the only copies of these protocol test suites and the VM client
key, which is why this file and `tests/protocol/` exist. If it
would hurt to lose, commit it to this repo or document its
recovery here. The protocol test suites live in
`tests/protocol/`; gates for future slices run from a clean clone
of this repo, never from a scratch copy.
