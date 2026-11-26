# Task Spec: 20261126-api-fastlane - Muse PC agent-API surface + fast lane

- **Task ID:** 20261126-api-fastlane (branch `agent/20261126-api-fastlane`)
- **Requested by:** Darek (main chat, confirmed 2026-11-26 ~00:18 ET: "yeah I want api on muse pc")
- **SDLC stage:** build
- **Autonomy level:** L2 (act on branch; merge after parent verification; deploy-for-proof on the PC is in scope per the task instruction, reversible by reinstalling the master build)
- **Repo / workspace:** ~/workspace/muse-pc-app (master c765b87 at spec time), fresh worktree off master

## Objective
Programs on the PC can submit tasks to the Muse PC app over a local persistent connection and stream results back. The backend is the Muse agent itself over the existing relay link (Darek, 2026-11-26: "no you are the api"): simple calls get a lightweight single-pass agent answer (fast lane), calls needing memory, tools, or judgment escalate to a full agent turn, and pre-authorized action batches execute locally without per-step agent round trips.

## Why
Muse PC is slower than an API because every action rides a full agent turn across the relay, with a fresh connection and approval boundaries per action. A persistent local endpoint with streamed results, two agent depths, and local batch execution removes the transport and orchestration latency while keeping one intelligence behind the surface. Source direction: DESIGN.md, "Direction: agent-API surface + fast lane (Darek, 2026-11-25)", as corrected 2026-11-26 (the agent is the API; there is no third-party model API and no API key anywhere in this design).

## Inputs
- DESIGN.md direction note (binding scope: local endpoint, fast lane, batch pre-authorization, honest limit).
- Existing machinery to reuse, not reinvent: link-core device connection (app/crates/link-core/src/device.rs), BatchStep schema + input_batch execution (protocol.rs, device handlers), tiers (tiers.json semantics), MCP host config pattern (mcp.rs: JSON config in the device data dir, loaded per use), env-knob pattern (MUSE_PING_INTERVAL_S precedent).
- Device data dir on the PC: C:\Users\darek\AppData\Roaming\com.muse.pc\link (holds device.key, pairing.json, tiers.json, mcp_servers.json, audit.jsonl).

## Outputs (named artifacts)
- New module(s) in app/crates/link-core implementing the endpoint, router, agent channel (api_task/api_chunk/api_result/api_escalate/api_subscribe frames), and batch executor glue; desktop app starts the endpoint on launch.
- DESIGN.md: the 2026-11-25 direction note is amended in place to record the 2026-11-26 correction (agent is the API, two depths, no external key).
- Config file (new, in the device data dir at runtime; sample + docs in repo): `api.json` (enabled, port, preauthorized_kinds). An install token file `api_token` generated on first run if absent. There is NO fastlane.json and no API key anywhere in this design (2026-11-26 correction).
- A persistent agent-side listener in the CLI crate (`muse-link api-listen`): holds the client connection, subscribes to api tasks, prints each incoming task, and sends reply chunks/results from stdin lines (the human/agent-operated answering mode used by the live proof and by real agent use afterwards).
- Protocol suite `tests/protocol/run_tests_api.sh` + fixtures (scripted subscriber client, local test clients) committed in the repo.
- Evidence file `API_EVIDENCE.md` at repo root: criteria results with commands, outputs, CI run ids, live-proof transcript.
- Windows installer from the existing build-windows GitHub Actions workflow for the deploy/proof step.

## Design decisions (fixed by this spec; the builder does not re-litigate)
- Endpoint transport: WebSocket server bound to 127.0.0.1 ONLY (default port 58742, config `api.json`, env override MUSE_API_PORT). Auth: bearer-style token in the first frame, from the `api_token` file in the data dir; wrong token closes the connection. JSON messages: `submit` (kind: "prompt" | "batch"), `chunk`, `done`, `error`, `escalated`.
- Prompt routing (router, unit-tested rule table): every prompt goes to the agent over the relay; the router only decides the DEPTH and handles batches. Caller may set `lane`: "fast" | "full" | "auto" (default auto). Rules: kind=batch (or batch attached) -> local execution, agent not involved; lane=fast -> api_task with depth "fast"; lane=full -> api_task with depth "full"; auto -> api_task with depth "fast" (the agent may escalate mid-task, below).
- Agent depths (same backend, two depths): depth "fast" = a single lightweight agent pass, answer only, no tool loop. Depth "full" = a full agent turn with memory, tools, and judgment. The depth is a field on the api_task frame; what the agent does with it is agent-side behavior, but the wire contract is: the agent answers with `api_chunk` frames (id, text) then a final `api_result` (id, done). Escalation: while answering a depth=fast task, the agent may send `api_escalate` (id) and continue the SAME task id as a full turn; the device forwards an `escalated` notice to the local caller and keeps streaming the same task. 
- Agent channel: the device sends `api_task` (id, prompt, depth) over its existing relay WSS; a client subscribed with `api_subscribe` receives tasks. If no subscriber is connected within 30 s of a submit, the local caller gets error `no_agent_subscribed` (timeout configurable for tests). The shipped subscriber is `muse-link api-listen` (CLI crate); tests use a scripted subscriber client speaking the same frames.
- Batch pre-authorization: batch steps reuse the existing BatchStep execution path. Pre-authorized step kinds default to: wait, uia_action (read-only actions only if the existing taxonomy distinguishes them; otherwise uia_action is NOT in the default set), scroll. Config `api.json` field `preauthorized_kinds` replaces the default set. A batch containing any kind outside the set is rejected whole (error names the step index and kind) and nothing executes. Tier checks still apply at execution time exactly as input_batch does today. One result frame per step, in order, then done.
- Audit: endpoint events (submit kind, lane decision, completion, rejection) are written to audit.jsonl with the existing actor/action/detail shape; prompt TEXT is not audited (kind + length only), keys never.

## Success criteria (numbered, testable, written before the build)
1. Endpoint auth and bind: a WS client on 127.0.0.1 with the correct token receives a ready reply; a wrong token is closed without a ready; the server socket is bound to 127.0.0.1 (shown by test or netstat in the live proof).
2. Batch streaming: a batch of 3 wait steps returns exactly 3 step results in order plus a done frame; a batch containing one non-preauthorized kind is rejected whole with the step index and kind in the error, and zero steps execute (no step results).
3. Router rules: unit tests cover every row of the routing table above (kind=batch -> local exec; lane=fast -> api_task depth fast; lane=full -> api_task depth full; auto -> api_task depth fast) and all pass.
4. Agent streaming: with a subscribed scripted test client that answers in multiple api_chunk frames, the local caller receives the chunks in order, reassembling to the client's exact full answer, followed by done; the recorded first-chunk arrival precedes the final chunk (streaming, not buffered).
5. Escalation round trip: with a subscribed test client, a depth=fast task that the client escalates (api_escalate mid-answer) delivers an `escalated` notice to the local caller and the final result still arrives under the same task id; with no subscriber, the caller receives `no_agent_subscribed` after the timeout (test may shorten the timeout via config).
6. No external credential surface: the design contains no API key, provider config, or third-party model call (grep evidence over the diff: no key fields, no provider base URLs); the only secret in the system is the local `api_token`, which never appears in audit.jsonl or status output (grep evidence).
7. Suites: `cargo test -p link-core` passes (existing + new), and tests/protocol/run_tests_api.sh passes end to end on the VM; the liveness suite still passes (no device-loop regressions).
8. Live proof on DAREK225 with the new build deployed: PC-local client shows health/ready OK; a wait-batch streams and completes locally; with no subscriber, a prompt returns `no_agent_subscribed`; `muse-link state` + a test exec still round-trip afterwards.
9. Real-agent round trip (the "you are the api" proof): with the REAL agent subscribed via `muse-link api-listen` operated by the parent during verification (not the builder, not a script), a prompt submitted from a PC-local client is answered by the agent and streamed back to the PC caller; the transcript (task id, prompt summary, streamed answer) is recorded in API_EVIDENCE.md. A scripted subscriber does NOT satisfy this criterion.
10. No collateral changes: tiers.json, pairing.json, mcp_servers.json on the PC are byte-identical before and after the deploy (hash evidence); the only new files in the data dir are api.json and api_token.

## Out of scope / boundaries
- No wiring of the real Muse as escalation subscriber (transport + test client only).
- No exposure beyond localhost; no relay-side API endpoint.
- No changes to approval tiers, pairing, or the chat pane; no lookalike Muse client.
- No third-party model API, provider client, or API key anywhere in the design, code, tests, or fixtures (2026-11-26 correction). The mock model servers from the pre-correction draft are not built.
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
