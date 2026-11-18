# SPEC: Cloudflare relay (hosted rendezvous) for Muse PC

Authorized by Darek 2026-11-18 ("Build the Cloudflare relay and switch
my PC over to it"), following the transport research verdict
(~/workspace/research_notes/muse-pc-anywhere-transport-20261118-2257/report.md):
Cloudflare Workers + Durable Objects, one developer-owned deployment,
free tier, end-user setup stays install + pairing code.

## Objective
Replace the localhost Rust relay with a hosted Cloudflare Worker +
Durable Object relay that speaks the EXISTING wire protocol
byte-for-byte, so the device agent and the CLI client change only
their relay URL (ws://127.0.0.1:8787 -> wss://<worker>.<subdomain>.workers.dev).
Both sides dial out on 443; no NAT traversal, no per-user accounts.

## Reference semantics (port faithfully)
`app/crates/relay/src/main.rs` (400 lines) is the behavioral spec:
- Rooms keyed by link_id. Hello is the first frame: token check,
  role (device|client), link_id required.
- Device pubkey TOFU pin per room; a hello with a different pubkey
  is rejected. Pins persist.
- Device is source of truth for its pairing code: announced in its
  hello and via `pairing_code` frames (adopted by the relay, NEVER
  forwarded to clients). Codes are never persisted.
- Client hello on an unpaired room: presented code must equal the
  room's expected code -> paired=true, code burned, client_pubkey
  pinned from the hello, device notified with `pairing_completed`
  then `client_key` frames (or pairing_completed_pending set if the
  device is offline, delivered on its next hello). Wrong code, or no
  code announced yet (unpaired + expected == None): reject.
- Re-pairing: a client hello on a paired room presenting the
  device's current rotated code burns it and REPLACES the client pin.
  A non-matching code on a paired room is ignored (normal reconnect).
- Device hello sequence: welcome{device_online:true} -> client_key
  frame (if paired/pin exists) -> pairing_completed (if pending) ->
  queued requests flushed in order. The client pin MUST reach the
  device before queued signed requests.
- Client hello sequence: welcome{device_online: <bool>}.
- Forwarding: device frames broadcast to all clients of the room;
  client request frames forward to the device, or queue when the
  device is offline (cap 100, drop oldest). Request types are the
  is_request() list in the Rust source, including `signed`.
- Spoof defense: relay-only frame types from a client (client_key,
  pairing_completed, pairing_code) are dropped, never forwarded.
- Persisted per room: device_pubkey, paired, client_pubkey,
  pairing_completed_pending. Nothing else. No secrets, no codes.

## Architecture
- One Worker: accepts WebSocket upgrades, reads the hello's link_id
  (hello arrives AFTER upgrade, as today: so the Worker accepts the
  socket, peeks the first frame for link_id, and forwards the socket
  to the room DO with the hello replayed — OR simpler: the client
  URL carries ?link=<link_id> as a routing hint and the DO still
  validates the hello's link_id matches. Choose whichever keeps the
  DO as the single stateful authority; the hello validation semantics
  above must hold exactly. If the query-hint route is chosen, agent
  and CLI append the query param from their configured link_id.)
- One Durable Object class (PairRoom), one instance per link_id via
  idFromName(link_id). SQLite storage (free tier requires SQLite
  DOs). WebSocket Hibernation API (state.acceptWebSocket) is
  mandatory; per-socket role/conn state via serializeAttachment.
  setWebSocketAutoResponse for ping/pong so idle keepalives do not
  wake the DO. Queue rows written ONLY for offline queueing; pins
  written only on mutation (free-tier rows-written discipline).
- wrangler.toml + TypeScript sources live in `cloud-relay/` at the
  repo root. The Rust relay crate stays untouched as the dev and
  emergency fallback.

## Client-side changes (Rust workspace)
- tokio-tungstenite currently has NO TLS feature: wss:// cannot
  connect. Add `rustls-tls-webpki-roots` (pure Rust, no native deps)
  in the workspace Cargo.toml so link-core and cli gain wss support.
  ws:// behavior unchanged. Windows CI must stay green.
- Default link_id derivation for multi-user use: when MUSE_LINK_ID
  is unset, agent/desktop derive `link-<first 16 hex of
  SHA-256(device pubkey)>`; the desktop console's pairing display
  shows the link_id next to the code. CLI: when MUSE_LINK_ID is
  unset at pair time it still defaults to dev-link (operator knows
  their link); no CLI UX change beyond accepting the derived value
  via env as today. Explicit MUSE_LINK_ID always wins (Darek's PC
  keeps dev-link).

## Success criteria (testable, evidence required)
- C1: `wrangler dev` local instance passes a protocol test suite
  (node, ws library) covering: token rejection, device TOFU pin +
  mismatch rejection, pairing happy path (welcome flags, code burn,
  pin set), wrong-code rejection, unpaired-no-code rejection (race
  fix), re-pair pin replacement, pairing_completed_pending delivery
  on device reconnect, queue + flush order (client_key BEFORE queued
  requests), queue cap 100 drop-oldest, spoofed relay-only frames
  from clients dropped, device broadcast to 2 clients.
- C2: State survives DO eviction: pair, disconnect everything, force
  a fresh DO instance (new wrangler dev process is acceptable
  evidence locally), reconnect: pins and paired flag intact, queued
  requests (queued while device offline) still flush.
- C3: Rust workspace builds with wss support: existing offline
  workspace build exit 0; a ws client smoke against wrangler dev
  using the REAL muse-link CLI (hello + pair + one signed exec
  round trip against a local agent or the existing suite harness)
  passes. Windows CI on the branch green.
- C4: Free-tier discipline in code: hibernation API used (no
  state.accept), auto-response ping/pong set, storage writes only on
  trust mutation or offline queueing. Evidenced by code inspection
  notes in the evidence file.
- C5: `wrangler deploy --dry-run` (or deploy to a scratch name)
  succeeds; wrangler.toml declares the DO class + SQLite migration.

## Out of scope
- The actual production deploy + PC switch-over (parent does it
  after merge: wrangler login is Darek's OAuth click).
- Custom domain (workers.dev subdomain is the launch address).
- Any wire-protocol change; any change to the Rust relay crate.
- Removing or deprecating the local relay.

## Execution limits
- Branch `agent/20261118-cf-relay`, fresh worktree, lock file with
  heartbeat <=15 min, terminal states awaiting-merge / failed only.
  Coordinator never merges. `git add` explicit paths only.
- Node deps: wrangler + ws only, installed in cloud-relay/ (npm).
  VM egress: POST to api.cloudflare.com verified working
  2026-11-18; crates.io via the existing rsproxy config (copy
  app/.cargo/config.toml into the worktree before cargo runs).
- Evidence file CF_RELAY_EVIDENCE.md at repo root of the branch:
  per-criterion PASS/FAIL with command output excerpts, test counts,
  and the local test assets' paths.
