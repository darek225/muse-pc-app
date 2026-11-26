# Task Spec: 20261126-api-fastlane - Muse PC agent-API surface + fast lane

- **Task ID:** 20261126-api-fastlane (branch `agent/20261126-api-fastlane`)
- **Requested by:** Darek (main chat, confirmed 2026-11-26 ~00:18 ET: "yeah I want api on muse pc")
- **SDLC stage:** build
- **Autonomy level:** L2 (act on branch; merge after parent verification; deploy-for-proof on the PC is in scope per the task instruction, reversible by reinstalling the master build)
- **Repo / workspace:** ~/workspace/muse-pc-app (master c765b87 at spec time), fresh worktree off master

## Objective
Programs on the PC can submit tasks to the Muse PC app over a local persistent connection and stream results back, with simple prompts answered by a plain model API (fast lane) and anything needing the agent escalated over the existing relay link; pre-authorized action batches execute locally without per-step agent round trips.

## Why
Muse PC is slower than an API because every action rides a full agent turn across the relay. This removes transport and orchestration latency for the classes of work that do not need the agent. Source direction: DESIGN.md, "Direction: agent-API surface + fast lane (Darek, 2026-11-25)".

## Inputs
- DESIGN.md direction note (binding scope: local endpoint, fast lane, batch pre-authorization, honest limit).
- Existing machinery to reuse, not reinvent: link-core device connection (app/crates/link-core/src/device.rs), BatchStep schema + input_batch execution (protocol.rs, device handlers), tiers (tiers.json semantics), MCP host config pattern (mcp.rs: JSON config in the device data dir, loaded per use), env-knob pattern (MUSE_PING_INTERVAL_S precedent).
- Device data dir on the PC: C:\Users\darek\AppData\Roaming\com.muse.pc\link (holds device.key, pairing.json, tiers.json, mcp_servers.json, audit.jsonl).

## Outputs (named artifacts)
- New module(s) in app/crates/link-core implementing the endpoint, router, fast-lane client, and batch executor glue; desktop app starts the endpoint on launch.
- Config files (new, in the device data dir at runtime; samples + docs in repo): `api.json` (enabled, port) and `fastlane.json` (provider, base_url, model, key_file path). An install token file `api_token` generated on first run if absent.
- Protocol suite `tests/protocol/run_tests_api.sh` + fixtures (mock model server, test clients) committed in the repo.
- Evidence file `API_EVIDENCE.md` at repo root: criteria results with commands, outputs, CI run ids, live-proof transcript.
- Windows installer from the existing build-windows GitHub Actions workflow for the deploy/proof step.

## Design decisions (fixed by this spec; the builder does not re-litigate)
- Endpoint transport: WebSocket server bound to 127.0.0.1 ONLY (default port 58742, config `api.json`, env override MUSE_API_PORT). Auth: bearer-style token in the first frame, from the `api_token` file in the data dir; wrong token closes the connection. JSON messages: `submit` (kind: "prompt" | "batch"), `chunk`, `done`, `error`, `escalated`.
- Prompt routing (router, unit-tested rule table): caller may set `lane`: "fast" | "agent" | "auto" (default auto). Auto rules: batch attached or kind=batch -> local execution; lane=agent -> escalate; prompt with fast lane configured -> fast lane; prompt with fast lane NOT configured -> error `fastlane_not_configured`, unless the submit sets `escalate_if_unconfigured: true`, in which case escalate. Fast-lane transport error mid-stream -> error frame (no silent fallback to the agent).
- Fast-lane client: HTTPS streaming POST, two provider shapes selected by config only: `openai-compatible` (POST {base_url}/chat/completions, Authorization: Bearer, SSE `data:` lines) and `anthropic` (POST {base_url}/v1/messages, x-api-key + anthropic-version: 2023-06-01, SSE event lines). Default base_urls: https://api.openai.com/v1 and https://api.anthropic.com. Model name from config. Chunks are forwarded to the local caller as they arrive.
- Key handling: the key is read from the file named by `key_file` in fastlane.json (or env MUSE_FASTLANE_API_KEY, which wins). The key value is NEVER logged, audited, echoed in errors, or returned by any status surface. Status reports only: provider, model, configured true/false.
- Escalation: the device sends a new link-protocol frame kind `api_task` (id, prompt) over its existing relay WSS; a client subscribed with `api_subscribe` receives it and answers with `api_result` (id, text); the device streams that text to the waiting local caller as the task result (chunk + done, marked `escalated: true`). If no subscriber is connected within 30 s, the local caller gets error `no_agent_subscribed`. This builds the transport; a test client plays the agent in tests and in the live proof. Wiring the real Muse as the subscriber is out of scope.
- Batch pre-authorization: batch steps reuse the existing BatchStep execution path. Pre-authorized step kinds default to: wait, uia_action (read-only actions only if the existing taxonomy distinguishes them; otherwise uia_action is NOT in the default set), scroll. Config `api.json` field `preauthorized_kinds` replaces the default set. A batch containing any kind outside the set is rejected whole (error names the step index and kind) and nothing executes. Tier checks still apply at execution time exactly as input_batch does today. One result frame per step, in order, then done.
- Audit: endpoint events (submit kind, lane decision, completion, rejection) are written to audit.jsonl with the existing actor/action/detail shape; prompt TEXT is not audited (kind + length only), keys never.

## Success criteria (numbered, testable, written before the build)
1. Endpoint auth and bind: a WS client on 127.0.0.1 with the correct token receives a ready reply; a wrong token is closed without a ready; the server socket is bound to 127.0.0.1 (shown by test or netstat in the live proof).
2. Batch streaming: a batch of 3 wait steps returns exactly 3 step results in order plus a done frame; a batch containing one non-preauthorized kind is rejected whole with the step index and kind in the error, and zero steps execute (no step results).
3. Router rules: unit tests cover every row of the routing table above (auto+fastlane configured -> fast; lane=agent -> escalate; unconfigured + no flag -> fastlane_not_configured; unconfigured + flag -> escalate; kind=batch -> local exec) and all pass.
4. Fast lane against the mock: the committed mock server (both provider shapes) streams a known answer; for each shape, the endpoint returns chunks that reassemble to that exact answer, and the recorded first-chunk time is under the recorded full-completion time (streaming, not buffered).
5. Escalation round trip: with a subscribed test client, a lane=agent prompt returns the test client's reply text to the local caller, marked escalated; with no subscriber, the caller receives `no_agent_subscribed` after the timeout (test may shorten the timeout via config).
6. Key hygiene: with a dummy key configured, no occurrence of the key string appears in audit.jsonl, endpoint error messages, or status output (grep evidence); status output shows provider, model, configured=true.
7. Suites: `cargo test -p link-core` passes (existing + new), and tests/protocol/run_tests_api.sh passes end to end on the VM; the liveness suite still passes (no device-loop regressions).
8. Live proof on DAREK225 with the new build deployed: PC-local client shows health/ready OK; a wait-batch streams and completes; a prompt in the pre-key state returns `fastlane_not_configured`; an escalation round trip succeeds via a subscribed test client over the production relay; `muse-link state` + a test exec still round-trip afterwards.
9. GATED (Darek's credential): with a real model API key configured via the vault flow, a simple prompt returns a real streamed fast-lane answer with first-chunk and total times recorded. Until the key exists this criterion is reported BLOCKED with the exact ask; it does not block criteria 1-8 or 10.
10. No collateral changes: tiers.json, pairing.json, mcp_servers.json on the PC are byte-identical before and after the deploy (hash evidence); the only new files in the data dir are api.json, fastlane.json, api_token.

## Out of scope / boundaries
- No wiring of the real Muse as escalation subscriber (transport + test client only).
- No exposure beyond localhost; no relay-side API endpoint.
- No changes to approval tiers, pairing, or the chat pane; no lookalike Muse client.
- No real API key in the repo, tests, fixtures, or evidence (mock + dummy strings only).
- Do not touch the Bryce/Kairos trees, the voxel project, or the GI Go Home work on the PC.

## Tools allowed
- git/gh headless on this repo only; cargo with the existing rsproxy config (app/.cargo/config.toml) and --offline preference; the existing build-windows workflow; the Muse PC link for deploy and proof.
- Denied: git add -A (explicit paths only); any spend; any use of Darek's personal accounts or keys.

## Execution limits
- Max retries / pivot: 3 failures on one approach, then diagnose to mechanism and change approach (diagnosis written into the next attempt).
- Heartbeat: coordinator lock file updated at least every 15 min; terminal states only (awaiting-merge / failed).
- Concurrency: one branch, one worktree; the coordinator never merges; the parent independently re-runs the gates before merging.
- Stop condition: criteria 1-8 and 10 evidenced in API_EVIDENCE.md, or a hard blocker reported with its mechanism.

## Failure path
- Retry: safe for test runs and CI builds.
- Rollback: branch is disposable; the PC deploy rolls back by reinstalling the master installer (staged at ~/workspace/muse-pc-ops/linkfix-ci/ is the pre-fix build; use the master build from CI instead if a rollback is needed after this merge).
- Escalate: anything needing Darek (the API key; a product decision the spec does not cover) goes to the parent chat, never improvised.

## Evidence required for completion
- CI run id for the branch's Windows build + cargo test output.
- tests/protocol/run_tests_api.sh output (PASS lines) on the VM.
- Live-proof transcript on DAREK225 (commands + outputs) in API_EVIDENCE.md.
- Files on disk: spec, code, suite, evidence, all committed on the branch with explicit-path staging.

## Evaluation (filled by a different agent than the builder)
- Evaluator: the parent (this chat) re-runs cargo tests + the API suite, reads API_EVIDENCE.md against the artifacts, and repeats the live proof checks before merging.
- Criteria results: recorded in the merge commit message and reported in chat as 1..10 PASS/FAIL/BLOCKED with evidence.
- Verdict: accept / rework / reject
