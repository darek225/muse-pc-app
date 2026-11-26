# Muse PC: design draft

Status: v0.3, 2026-11-16. Owner: Darek (product), Muse (build).
Every contested choice in this version was settled by a weighted decision
matrix in `DECISION_MATRICES.md` (13 matrices); this document adopts the
max-scoring option in each case and says so where the v0.1 draft lost.
v0.3 folds in the 100-scenario stress pass (`SCENARIOS.md`): the design
scored YES 36 / PARTIAL 47 / NO 17 as v0.2 and YES 79 / PARTIAL 13 /
NO 8 after the section 10 additions, with every remaining NO an
accepted limit (physics, platform, or policy).
Supersedes: the git-polling PC runner (built and retired 2026-11-16).

## 1. What it is

A standalone desktop app that gives any Muse a full, permissioned link
to any PC, and puts the Muse chat on that PC. One install, one tray
icon, one pause button.

The app's job: let Muse do anything on the PC that a good engineer
sitting at the keyboard could do, through whichever channel does it
best — and cost essentially nothing while idle.

Product shape: this is the local half of Muse. The cloud agent thinks;
the PC app acts. It is not built for Darek specifically; he is user one.

## 2. Universality: any PC, any Muse (hard requirements)

Any PC:
- Windows 10 1809+ and Windows 11, x64 and ARM64 builds.
- Runs on a 4 GB RAM, dual-core floor machine, not just a gaming laptop.
- No administrator rights, no prerequisites: no Python, no git, no
  Tailscale, no developer tools. One signed installer, under ~15 MB.
- Works behind NAT, home routers, and corporate firewalls: outbound
  port 443 only, nothing inbound, nothing to configure.
- Metered-connection aware: visual streaming caps its bitrate and the
  app never downloads updates on a metered link without asking.

Any Muse:
- Multi-tenant from day one. The relay keys connections by Muse
  account, not by anything Darek-specific.
- The user signs in with their Muse account inside the app (M7 winner);
  their Muse, on any surface, then sees the linked PC as tools.
- Device management is account-level: link multiple PCs, name them,
  revoke any of them from the app or from Muse, effective immediately.
- Nothing in the protocol assumes one user, one PC, or this developer.

## 3. Hard resource budget (design constraints, not aspirations)

- Idle CPU: ~0%. No polling loops, no timers scanning disk or network.
  The link is one persistent outbound WebSocket (M2 winner); the only
  idle traffic is a keepalive ping every 45s.
- Idle RAM: under 60 MB total. Tauri shell (M1 winner: Rust core +
  system WebView2), not Electron (scored 87 vs Tauri's 122, on RAM).
- Idle disk: zero writes except the audit log when something happens.
- Battery: no wake locks. On sleep the socket drops; reconnect with
  backoff on wake. Work queues at the relay while the PC is asleep.
- Visual capture is on-demand only, started when a GUI task starts,
  stopped when it ends. Never a continuous screen stream at idle.

## 4. The capability stack

Five channels, in the order the agent must prefer them (M11 winner).
Darek's rule: always the most efficient channel that gets the best
result; drop down the stack only when the channel above cannot do it.

1. **CLI / API.** Real command-line tools and app APIs: git, gh, package
   managers, cloud CLIs, REST APIs called from the PC (the PC's network
   is clean — no egress proxy — so POSTs and direct connections work).
2. **Scripting.** PowerShell, Python, and per-app scripting surfaces:
   Blender's bpy, Office COM, Photoshop scripting, SolidWorks API. The
   app ships small bridge shims for the big ones, Blender first.
3. **MCP.** The app is an MCP host in both directions: it exposes the PC
   itself as MCP tools, and it can load third-party MCP servers
   (Blender MCP, filesystem, browser, the ecosystem) and re-expose them
   over the link.
4. **Structured GUI (UI Automation).** Windows UIA gives the real
   element tree of any app: the agent clicks elements by identity and
   types into fields by handle. Far faster and more reliable than
   pixels; this is how most "GUI-only" apps should actually be driven.
5. **Visual GUI (pixels).** DXGI screen capture, Muse vision reads the
   screen, SendInput mouse/keyboard acts. For canvas apps, games,
   broken accessibility trees, and verification. Always paired with a
   watch mode and instant user takeover.

M5 winner is the hybrid (UIA first, vision fallback, 90 points): either
alone loses — UIA-only breaks on canvas and custom-drawn apps,
vision-only is slow and flaky as a primary path.

The router lives agent-side, but the app reports, per installed app,
which channels exist (has CLI? has scripting? UIA tree quality? known
MCP server?) so the choice is informed, not guessed. When a channel
fails mid-task, the agent falls down one level and notes it.

### Seeing and playtesting (subsystem, full design in PLAYTEST.md)

For games and visual apps the stack above composes into a playtest
subsystem with three modes: scripted playtests (bots and scenario
files run on the PC at full speed, with engine-state assertions),
agent-driven play through the vision loop for deliberate work (menus,
flows, exploration), and watch mode (the agent observes play and
flags defects with timestamped evidence frames). Seeing prefers
in-engine capture (UE screenshot/SceneCapture), then per-window
Windows.Graphics.Capture, then DXGI desktop capture, always paired
with telemetry. Playing prefers engine-native control (UE Remote
Control API, Python remote execution, Automation Driver for UMG),
then scripted bots, then SendInput, then an optional virtual-gamepad
module. The 1-3s vision-loop latency is a stated design constraint,
not a surprise: reaction-speed validation runs locally, judgment
runs in the agent.

## 5. Architecture

```
 Any PC                                  Cloud                     Any Muse
 ┌───────────────────────────┐      ┌──────────────────────┐      ┌────────────┐
 │ Muse PC app (Tauri/Rust)  │      │ Relay                │      │ Muse     │
 │  ├─ link agent (Rust)     │ WSS  │ Cloudflare Worker +  │ WSS  │  link      │
 │  │   exec/files/proc/UIA  │◄────►│ Durable Object per   │◄────►│  client    │
 │  │   capture/input/MCP    │      │ account/device       │      │            │
 │  ├─ WebView UI            │      │ store-and-forward    │      └────────────┘
 │  │   chat + link console  │      │ while PC is offline  │
 │  └─ Tray: status/pause    │      └──────────────────────┘
 └───────────────────────────┘
```

- **Relay:** Cloudflare Worker + Durable Objects (M3 winner, 140;
  Ably second at 136). Per-account Durable Object authenticates both
  ends, forwards frames, and holds work while a PC is asleep or
  offline. If Darek extends his no-Cloudflare call (made for Frontier's
  game hosting) to this product, Ably is the drop-in replacement and
  nothing else in this design changes.
- **Offline behavior:** relay store-and-forward only (M10 winner).
  v0.1's git-queue fallback scored 36/75 — it needs git, a GitHub
  account, and a credential setup, which strangers will not have. It
  survives only as Darek's private dev tooling, outside the product.
- **Agent implementation:** Rust, in-process with the Tauri core
  (M6 winner), because UIA/COM access is first-class in Rust and
  painful in Go/Node sidecars. A watchdog restarts the core if it
  crashes, covering the accepted isolation cost.
- **Agent side:** the user's Muse connects to the relay and gets the
  PC as tools: `pc.exec`, `pc.read/write`, `pc.uia_*`, `pc.screen_*`,
  `pc.mcp_*`, with streaming output.

## 6. Protocol sketch

- **Pairing (M7 winner):** the user signs in with their Muse account
  in the app (OAuth). Linking a device shows a 6-digit confirmation
  code the user approves in Muse once. The app generates an Ed25519
  device keypair at first run; the public key registers to the account.
  Revoking a device deletes its key server-side.
- **Encryption (M8 winner):** TLS everywhere plus every command frame
  signed by the agent's account key and verified against the device
  key — a stolen relay session still cannot forge commands. Full E2E
  scored 72 vs 76 and is a roadmap item, not v1: the agent endpoint
  holds the data by design, so E2E's marginal protection does not yet
  pay its complexity and support cost. It ships first if the relay
  ever becomes third-party infrastructure.
- **Frames:** JSON messages, typed: `exec.start/output/exit`,
  `file.read/write/list/transfer`, `proc.start/list/kill`,
  `uia.snapshot/find/click/type`, `screen.shot/stream/input`,
  `mcp.call`, `approval.request/decision`, `sys.info`, `ping`.
- **Streaming:** exec output and renders stream live into the chat and
  the app's console. Files transfer chunked with hashes.

## 7. Security and approvals

The trust core of the product; a PC link that can run anything is only
sellable if the user can see and stop everything.

- **Permission tiers per capability:** allow always / ask each time /
  never. Defaults: reads and status ask-free; shell exec asks until
  trusted; deletes, installs, and credential-adjacent actions always
  ask. Muse cannot widen its own tiers.
- **Approval cards in the app:** what will run, where, and why, with
  approve / deny / approve-always.
- **Audit log:** every command, file touch, and GUI action, timestamped,
  viewable and exportable in the app. Nothing runs off the record.
- **Kill switch:** tray menu and a global hotkey pause the link
  instantly; a paused app accepts no work. Closing the app closes it.
- **Runs as the user,** never admin, never a SYSTEM service. Elevation
  is a per-action UAC prompt the user clicks themselves.

## 8. Chat inside the app

- M4 winner: embed the real Muse web chat in the WebView (84 points;
  a native client scored 37 because no public chat API exists). The
  embed is the user's own signed-in session, so it works for any Muse
  user with their own history and account.
- Beside it, a native **Link console**: link status, current task with
  live output, approvals inbox, audit log, permission tiers, device
  list. When Muse runs something on the PC it appears here in real
  time with a stop button, instead of happening invisibly from a
  phone chat.
- The UI has its own design language, **Signal**, specified in
  `UI_DESIGN.md` (layout, tokens, components, voice, accessibility;
  decisions M14-M20), with a main-window mockup at
  `mockup-main-window.html` in the muse-pc-app folder.
- If a first-party chat API ever opens up, the embed swaps for a
  native client without touching the link core.

## 9. Distribution

M9 winner: signed direct installer (NSIS) + Tauri's updater over
signed releases (94 points). The Microsoft Store's MSIX sandbox fights
arbitrary process execution, the app's core function, and unsigned
installers lose SmartScreen trust with strangers. A Windows EV code
signing certificate is a launch cost to budget for. Dev builds for
Darek stay unsigned until then.

## 10. Hardening: the v0.3 additions

From the 100-scenario pass (full text and scenario mapping in
SCENARIOS.md section 2). These are requirements, not ideas; each
names the phase it lands in.

- **A1 Power, session, presence awareness** (Phase 1): battery/AC and
  session state as first-class signals; task-scoped wake locks;
  power-aware scheduling; foreground ownership — GUI/input channels
  never steal focus from an active user.
- **A2 Diagnostics pack** (Phase 1-3): crash dumps, event logs, perf
  counters, temperatures, long-run telemetry, thermal pause/resume.
- **A3 Task robustness** (Phase 1): tasks persist across reboots;
  checkpoint format for resume and cross-device handoff; single-writer
  arbitration between clients; queued-task TTL and preconditions.
- **A4 Bridge ecosystem** (Phase 3): a shim SDK and registry (ADB,
  Unity, peripherals, OBS, slicers, Roblox — Rojo file sync, the
  Studio MCP server Roblox ships inside Studio, and the Open Cloud
  API), each bridge reporting channel quality to the router.
- **A5 Undo and bulk guardrails** (Phase 1): content-addressed shadow
  copies of every agent-modified file, one-click restore per change
  or task; bulk operations over a threshold need approval and a
  snapshot; deletes land in 30-day shadow retention.
- **A6 Audio/video I/O** (Phase 3): mic, system-audio loopback,
  speaker, webcam — each its own tier, mic/cam always-ask by
  default, live capture badge in the console.
- **A7 Sandbox channel** (Phase 3): untrusted code runs isolated
  first (M13: Windows Sandbox, VM image fallback on Home editions);
  only artifacts get promoted to the host.
- **A8 Multi-device and delegation** (Phase 2-3): many PCs per
  account, routing by availability/capability, parallel splits,
  LAN-direct bulk transfer, multi-account links with separate tiers,
  scoped expiring delegated helper links, purge on unlink.
- **A9 Visual channel hardening** (Phase 3): per-monitor DPI-aware
  coordinates; adaptive encoder for weak GPUs.
- **A10 Trust invariants** (Phase 1-2): tiers enforced by the app,
  never the agent; passwords work through the Secure Vault — the app
  is a vault endpoint that fills a credential directly into the
  target field at the point of use, on the user's approval, so the
  agent orchestrates sign-ins without ever seeing, receiving, or
  logging the value (audit records the use, never the secret); new
  credentials created on the PC can be captured into the Vault the
  same way; a never-capture/never-control exclusion
  list (password managers by default); third-party remote-session
  indicator; console lock via Windows Hello.
- **A11 Local playbooks** (Phase 3): user-approved automations on
  local triggers, inside tiers, fully audited — how sub-second and
  always-on jobs run without the agent's reflexes in the loop.
- **A12 Per-app playbooks** (Phase 3): exploration mode for unknown
  apps produces a stored, reusable channel map and macro set; the
  app's knowledge of the user's software compounds over time.
- **A13 Self-setup invariant** (all phases, universal): the link
  bootstraps its own bridges. Any integration the design relies on
  must be installable and configurable by the agent through the
  link's own channels — plugin files dropped in by file ops, editor
  toggles driven through UIA/vision, dashboard and account flows
  driven in the browser with Vault-mediated sign-in. Human
  involvement collapses to two things only: approval cards for
  consequential acts (creating a credential, spending, deleting),
  and platform or identity challenges no software can click through
  (UAC prompts, CAPTCHAs, hardware keys). A setup step that "the
  user has to do" is a design defect to engineer around, not a
  permanent fixture. The single standing exception is installing
  Muse PC itself: nothing can install the installer.

## 11. Build plan

Stack: Tauri 2 (Rust core, WebView2 UI in React/TS),
tokio-tungstenite for WSS, `uiautomation` crate + windows-rs for
UIA/DXGI/SendInput, MCP over the link protocol. Relay: Cloudflare
Worker + Durable Objects (TypeScript), Ably as the documented swap.

- **Phase 0 — done:** protocol semantics proven by the polling runner
  (tasks, exit codes, streaming records, self-update). Retired.
- **Phase 1 — link core:** Tauri app, tray, OAuth sign-in + device
  pairing, WSS relay, exec + files + processes with streaming, audit
  log, kill switch. Success test: from chat, run a build on the PC and
  watch it stream in the app; idle CPU at 0% in Task Manager; repeat
  on a low-spec machine against the section 2 floor.
- **Phase 2 — chat + approvals:** embedded Muse chat, Link console,
  approval cards, permission tiers, multi-device management.
- **Phase 3 — depth:** UIA structured GUI, visual GUI with watch
  mode, MCP host both directions, Blender bridge, and the playtest
  subsystem (PLAYTEST.md): capture service, UE5 bridge (Remote
  Control, Automation Driver, Python remote execution), scenario
  runner, playtest reports. First real customer: the voxel game.
- **Phase 4 — product:** signed installer, auto-update, onboarding
  for a stranger (timed: install to first completed task in under
  5 minutes), name and pricing decided here.

## 12. Remaining human calls (not matrix questions)

1. Cloudflare: the matrix picked it (140) with Ably at 136. Darek's
   Frontier no-Cloudflare call was about game hosting; if he extends
   it here, the relay swaps and nothing else moves.
2. Name: working title "Muse PC".
3. Pricing: Phase 4. (Ship-inside-Muse vs standalone is settled as
   a design target by section 13; the packaging call stays Phase 4.)

## 13. Seamless with Muse (Darek, 2026-11-16)

Muse PC is not a separate product surface. It is Muse, extended
onto the PC:

- **Same account.** Signing into Muse PC is signing into Muse
  (OAuth, section M9). No Muse PC account, no second password.
- **Same conversation.** The embedded chat is the user's real Muse
  chat (the muse.ai web surface in the WebView), so threads,
  history, and identity are continuous across web, the Muse app,
  and Muse PC. A conversation started on the phone continues on
  the PC console and back.
- **The link is a Muse capability.** The PC appears inside Muse
  as a connected device: link state, running jobs, and the record
  are visible from any Muse surface, and Muse reaches the PC
  through the same link the console displays. One link, two views.
- **Approvals anywhere.** An approval is a relay-level object, not
  local UI state. The PC console is its home and the audit log
  lives on the device, but a decision can be made from any
  signed-in Muse surface (for example, approving from the phone
  while away from the PC).
- **Boundary, stated plainly:** everything above is buildable from
  this side except literal integration into the shipped Muse app,
  which is Meta's side of the fence. The build targets the
  requirement with the real Muse sign-in and the real Muse chat;
  it never ships a lookalike client or a parallel account system.


## Direction: agent-API surface + fast lane (Darek, 2026-11-25)

Darek's call (2026-11-25): the API pattern should be built into Muse PC; it would be an improvement in some cases. Context: Muse PC is slower than an API because every action rides a full agent turn across the relay, with per-step approval boundaries. Scope of the improvement:

- **Local API endpoint in the PC app**: programs on the PC can submit tasks and stream results over a persistent connection, instead of each action being a separate relay round trip.
- **Fast lane**: requests that do not need the full agent (no memory, tools, or judgment) route to a plain model API and return in API time; anything needing the agent escalates to Muse. Same layering as the continuous-AI design: fast layer answers, deliberative layer thinks.
- **Batch pre-authorization**: pre-authorized action classes execute locally in batches without waiting on the agent per step (extends the existing input_batch mechanism).
- **Honest limit**: tasks that need the agent still run at agent-turn speed. This removes transport and orchestration latency, not reasoning latency. No official API key for the Muse runtime exists to expose; this is a bridge built from the app, the relay, and a model API key for the fast lane.

**Correction (Darek, 2026-11-26, "no you are the api"):** the paragraph above is superseded on the fast-lane backend. There is NO third-party model API, no provider client, and no API key anywhere in this design. The endpoint's backend is Muse itself over the existing link: a prompt submitted on the PC routes to the subscribed agent as an `api_task` frame at one of two depths, and the agent's answer streams back. The fast lane is a lightweight single agent pass (depth "fast": answer only, no tool loop); escalation is the agent continuing the SAME task as a full turn (depth "full": memory, tools, judgment), signalled mid-stream with `api_escalate`. Same backend, two depths, not two services. The local endpoint, the streamed results, and batch pre-authorized local execution stand as scoped above. Built per SPEC_API.md as amended (branch agent/20261126-api-fastlane).
