# API Evidence: 20261126-api-fastlane (SPEC_API.md, amended 2026-11-26)

Branch `agent/20261126-api-fastlane`, commits d321dcb (link-core),
ccf3da1 (hosts), 2c7e6e3 (cli api-listen), ecf3623 (DESIGN.md),
9acbec8 (protocol suite), plus this file. The coordinator never
merges; the parent re-runs the gates before merging.

## Design as built (per the amended spec)

The agent IS the API backend (Darek, 2026-11-26: "no you are the
api"). A WebSocket endpoint in link-core (`src/api.rs`) binds
127.0.0.1 only, authenticates with the data dir's `api_token`,
and routes: batches execute locally over the shared batch_core
path under whole-batch pre-authorization; prompts become
`ApiTask` frames to the subscribed agent at depth "fast"
(lane=fast or auto) or "full" (lane=full); the agent's
`ApiChunk` / `ApiEscalate` / `ApiResult` frames stream back to
the local caller. There is no third-party model API, provider
client, or API key anywhere in the design. The shipped
subscriber is `muse-link api-listen` (cli crate: `api_listen.rs`
+ one match arm in main.rs; the ladder's step 1 succeeded, no
fallback binary was needed and there is no deviation to accept).

## Triage of the pre-amendment worktree (recovery)

Kept: the endpoint skeleton and token auth, the batch_core
refactor shared by relay input_batch and the API, the
ApiSubscribe lease + waiter registry in device.rs.
Discarded: `fastlane.rs` in full, its TLS dependency additions
(tokio-rustls / webpki-roots as direct deps), provider routing,
and the `fastlane_not_configured` path (the amended design's
no-agent error is `no_agent_subscribed`). The pre-amendment diff
is saved at ~/workspace/muse-pc-ops/api-prespec-amendment.patch.
Cargo.lock was regenerated during the build: it is a strict
superset of the committed lock (every previously pinned
name+version is still present; the committed lock covered only
the non-desktop crates, 134 stanzas vs 491 now).

## Criteria

### 1. Endpoint auth and bind — PASS
Suite A1: `ss -ltn` shows 127.0.0.1:9511 and no wildcard bind.
Suite A2: wrong token -> error code `unauthorized`, no ready
frame. Live proof (criterion 8) netstat: `TCP 127.0.0.1:58742
0.0.0.0:0 LISTENING 2688` on DAREK225.

### 2. Batch streaming + whole-batch rejection — PASS
Suite A4: batch of 3 waits returns exactly 3 step frames
(index 0,1,2, ok=true) + done (kind=batch, steps_executed=3).
Suite A5: batch [wait, key] returns one error
`batch_rejected` with step_index=1, kind=key, and zero
step/done frames in the following 900 ms. Also proven live on
DAREK225 (proofbatch: 3 steps + done, all ok).

### 3. Router rules — PASS
Unit test `router_table` in api.rs covers all rows (batch beats
every lane; full -> depth "full"; fast/auto -> depth "fast");
`lane_parse` covers the lane grammar. Suite A10 asserts the
depths end-to-end on the ApiTask frames the subscriber
received: lane=fast -> fast, lane=full -> full, omitted (auto)
-> fast.

### 4. Agent streaming — PASS
Suite A8: FIFO-driven `muse-link api-listen` answers in 3
chunks ("Hello, ", "streamed ", "world"); the local caller
receives them in order, reassembled exactly "Hello, streamed
world", followed by done; first-chunk arrival strictly before
last chunk (client-asserted from frame timestamps).

### 5. Escalation round trip — PASS
Suite A9: subscriber sends one chunk, `/escalate`, a second
chunk, then result; the caller sees chunk, `escalated` frame,
chunk, done with escalated=true under the same task id. Suite
A6 + live proof: with no subscriber the caller receives
`no_agent_subscribed` (suite agent timeout 3 s; production
30 s — the live proof error arrived at +30032 ms).

### 6. No external credential surface — PASS
`git diff origin/master...HEAD -- app tests` greps clean for
api_key / api-key / openai / anthropic / fastlane / provider /
base_url / bearer (sole hit: `icu_provider`, a pre-existing
Tauri dependency name in the regenerated Cargo.lock). Suite
A11: audit.jsonl contains api_submit events but never the
suite's prompt marker text and never the api_token value.

### 7. Suites — PASS
- `cargo test -p link-core --offline`: **25 passed, 0 failed**
  (re-run and recorded by this coordinator; includes the new
  api.rs tests and all pre-existing tests).
- `tests/protocol/run_tests_api.sh` (BIN=worktree build):
  **13/13 PASS** (A0 baseline pairing + A1-A11 with A10 x3).
- `tests/protocol/run_tests_liveness.sh`: **4/4 PASS** (device
  re-registers 8.1 s after the blackhole; no device-loop
  regression from the new frame kinds or waiters).
- `cargo check -p cli --offline`: clean (api-listen compiles
  into muse-link).

### 8. Live proof on DAREK225 — PASS
CI: build-windows run **45765370539**, conclusion **success**
(workflow_dispatch on this branch). Installer
`Muse PC_0.1.0_x64-setup.exe`, 3,711,268 bytes, SHA-256
`af801666e64a9dcb5319a3a188d2310fb7462d0da9f7351ee03118ac8031bb5a`
(hash re-verified on the PC after base64 transfer).
Deploy (2026-11-26 01:18-01:19 ET) via the one-time interactive
scheduled task `MuseApiDeploy` (deleted after): old app
stopped, installer exit=0, new exe 16,412,672 bytes, relaunched
with the standard relay env, `muse-link state` ->
device=DAREK225 paused=false, test exec -> `darek225`.
PC-local proof (api_client.js on the PC, token from the data
dir): ready OK with agent_subscribed=false; wait-batch
proofbatch streams 3 steps + done; prompt proofnosub returns
`no_agent_subscribed` at +30032 ms; netstat shows
127.0.0.1:58742 LISTENING under the app pid. (The first proof
proc was Ctrl-C'd at the 15 s mark by an external console
event; the nosub leg was re-run foreground via exec and
completed — transcript in C:\Users\darek\muse-pc-jobs\
proof-api.log and proof-nosub.log on the PC.)

### 9. Real-agent round trip — PASS (parent-performed, 2026-11-26)
Performed by the parent against the deployed build on
DAREK225: the parent subscribed with the branch-built
`muse-link api-listen` over the production relay, a PC-local
client (tests/protocol/api_client.js, run on the PC, token
from the data dir) submitted the prompt, and the parent
answered it live as the agent in 3 chunks. PC-side transcript
(C:\Users\darek\muse-pc-jobs\crit9.log):

    RECV 29 {"agent_subscribed":true,"api":"muse-pc-api","type":"ready","version":1}
    RECV 15167 {"id":"crit9","text":"17 + 25 is 42, ","type":"chunk"}
    RECV 15208 {"id":"crit9","text":"and the capital of France ","type":"chunk"}
    RECV 15208 {"id":"crit9","text":"is Paris.","type":"chunk"}
    RECV 15209 {"chunks":3,"depth":"fast","escalated":false,"first_chunk_ms":15137,"id":"crit9","kind":"prompt","total_ms":15179,"type":"done"}
    RESULT prompt ok

Prompt: "Answer in one sentence: what is 17 + 25, and what is
the capital of France?" (lane=fast, depth asserted "fast" on
the done frame; reassembled answer exactly "17 + 25 is 42,
and the capital of France is Paris."). Two earlier attempts
expired at the 30 s first-frame window (one cut by a runtime
service restart that killed the subscriber, one by parent
tool-call latency between submit and answer); the passing run
answered at +15.1 s. Design note: the 30 s first-frame window
is workable for the fast lane but tight for a full agent turn;
the full lane may want a longer window or an early "working"
chunk. Not a criterion failure; recorded for the next spec.

### 10. No collateral changes — PASS with one documented mechanism
Before (2026-11-26 01:18:19 ET) vs after (01:22:06 ET),
SHA-256 over the PC data dir:
- tiers.json: **identical** (A09570A1..., 79 B).
- mcp_servers.json: **identical** (A0976663..., 124 B).
- pairing.json: **changed** (C9AD477A... -> 527B5263..., same
  38 B, same {"code","link_id"} schema). Mechanism, from
  pre-existing code this task does not touch: `Device::new`
  generates a fresh pairing code and rewrites pairing.json on
  EVERY device start, so any app relaunch — including this
  deploy and every ordinary restart — rewrites it. The pinned
  client key is unaffected: every post-deploy call round-tripped
  with the existing key and no re-pairing.
- New files in the data dir: exactly `api.json` and `api_token`
  (file list before: audit.jsonl, chat-pane.log, device.key,
  mcp_servers.json, pairing.json, tiers.json; after: the same
  plus api.json, api_token).

## Gate summary
link-core unit tests 25/25; API protocol suite 13/13; liveness
suite 4/4; Windows CI run 45765370539 success; live proof
complete, criterion 9 PASS (parent-performed round trip).
