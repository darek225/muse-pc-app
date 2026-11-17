# Muse PC: decision matrices

Run 2026-11-16 at Darek's order ("run matrixes on everything in the document
and make it max scoring"). Method: criteria weighted 1-5 by importance to
this product, options scored 1-5 per criterion, weighted total decides.
DESIGN.md v0.2 adopts every winner. Scores are engineering judgment, stated
plainly so they can be argued with.

Result line: 20 matrices. Draft v0.1 picks survive 9, refined 1 (pairing),
overturned 1 (git degraded mode is out of the product). M12-M13 were added
2026-11-16 with the 100-scenario pass (SCENARIOS.md); M14-M20 are the UI
matrices for UI_DESIGN.md, added the same day.

## M1. App shell

Weights: idle resource cost 5, chat embed quality 4, Windows API depth 4,
dev speed 4, cross-platform future 3, install size 3, auto-update 3. Max 130.

| Option | Idle | Embed | WinAPI | Dev | Xplat | Size | Update | Total |
|---|---|---|---|---|---|---|---|---|
| Tauri 2 (Rust + WebView2) | 5 | 5 | 4 | 4 | 5 | 5 | 5 | **122** |
| .NET WinUI 3 | 4 | 4 | 5 | 3 | 2 | 3 | 3 | 92 |
| Electron | 1 | 5 | 3 | 5 | 5 | 1 | 4 | 87 |
| Flutter desktop | 3 | 2 | 3 | 3 | 4 | 3 | 2 | 74 |

Winner: **Tauri 2**. Electron's idle RAM alone disqualifies it against the
resource budget.

## M2. Transport

Weights: idle cost 5, latency 5, NAT/firewall reliability 4, offline
behavior 3, simplicity 3, battery 3. Max 115.

| Option | Idle | Latency | NAT | Offline | Simple | Battery | Total |
|---|---|---|---|---|---|---|---|
| Persistent WebSocket (WSS) | 5 | 5 | 5 | 3 | 3 | 5 | **103** |
| SSE down + POST up | 4 | 4 | 5 | 3 | 4 | 4 | 93 |
| HTTPS long-poll | 3 | 3 | 5 | 3 | 4 | 3 | 80 |
| Git polling (retired runner) | 1 | 1 | 5 | 4 | 5 | 2 | 63 |

Winner: **persistent WSS**. Polling finishes last, which is the runner's
post-mortem in one row.

## M3. Relay

Weights: WebSocket support 5, multi-tenant scale 5, ops burden 5,
store-and-forward 4, cost at scale 4, privacy/control 4, global latency 3,
low lock-in 3. Max 165.

| Option | WS | Scale | Ops | S&F | Cost | Privacy | Latency | Lock-in | Total |
|---|---|---|---|---|---|---|---|---|---|
| Cloudflare Worker + Durable Objects | 5 | 5 | 5 | 4 | 4 | 3 | 5 | 2 | **140** |
| Ably | 5 | 5 | 5 | 5 | 2 | 3 | 5 | 2 | 136 |
| Fly.io (+ Redis) | 5 | 4 | 3 | 3 | 3 | 4 | 4 | 4 | 124 |
| Supabase Realtime | 4 | 4 | 4 | 2 | 3 | 3 | 3 | 3 | 110 |
| Self-hosted VPS | 5 | 2 | 1 | 3 | 4 | 5 | 2 | 5 | 109 |

Winner: **Cloudflare Durable Objects, 140**, Ably a close second at 136.
Flag: Darek said "anything other than Cloudflare" about Frontier's game
hosting on 2026-11-16. Different problem (game servers), so the matrix ran
clean, but if he extends the veto to this product, Ably is the drop-in
runner-up and the design loses nothing.

## M4. Chat in the app

Weights: time to ship 5, is the real Muse (auth/history/features) 5,
works for any Muse user 4, maintenance 3, offline 2. Max 95.

| Option | Ship | Real | Any user | Maint | Offline | Total |
|---|---|---|---|---|---|---|
| Embed web chat (WebView2) | 5 | 5 | 5 | 4 | 1 | **84** |
| Link console only, no chat | 5 | 0 | 5 | 5 | 3 | 66 |
| Native chat client | 1 | 2 | 3 | 2 | 2 | 37 |

Winner: **embed**. A native client is blocked on a public chat API that
does not exist; scoring it honestly puts it last.

## M5. GUI automation stack

Weights: task coverage 5, end-to-end reliability 5, speed 4, dev effort 3
(higher = less), safety/watchability 3. Max 100.

| Option | Coverage | Reliability | Speed | Effort | Safety | Total |
|---|---|---|---|---|---|---|
| Hybrid: UIA first, vision fallback | 5 | 5 | 4 | 3 | 5 | **90** |
| UIA only | 3 | 5 | 5 | 3 | 5 | 84 |
| Vision only | 5 | 2 | 2 | 4 | 3 | 64 |

Winner: **hybrid**. UIA-only breaks on canvas apps, games, and Blender's
custom UI; vision-only is slow and flaky as the primary path. Together
they cover everything, which is what Darek specified.

## M6. Link-agent implementation

Weights: Windows API depth 5, dev speed 5, performance 4, crash isolation
3, single-binary simplicity 3. Max 100.

| Option | WinAPI | Dev | Perf | Isolation | Single | Total |
|---|---|---|---|---|---|---|
| Rust, in-process (Tauri core) | 5 | 3 | 5 | 2 | 5 | **81** |
| Go sidecar binary | 2 | 5 | 4 | 5 | 3 | 75 |
| Node sidecar | 2 | 5 | 3 | 5 | 2 | 68 |

Winner: **Rust in-process**. UIA through COM is the deciding factor; Go
and Node both make it painful. Accepted cost: an agent crash takes the UI
with it, mitigated by a watchdog that restarts the core.

## M7. Pairing and identity

Weights: stranger-proof UX 5, security 5, works for any Muse account 4,
dev effort 3 (higher = less), revocation 3. Max 100.

| Option | UX | Security | Any acct | Effort | Revoke | Total |
|---|---|---|---|---|---|---|
| Sign in with Muse (OAuth) + device keys | 5 | 5 | 5 | 3 | 5 | **94** |
| Pairing code + device keys | 3 | 4 | 4 | 4 | 4 | 75 |
| Paste an API key | 2 | 2 | 3 | 5 | 2 | 53 |

Winner: **OAuth sign-in + Ed25519 device keys**, with the 6-digit code
kept as the in-flow device confirmation. Refines the draft, which had
code-first.

## M8. Encryption

Weights: privacy from the relay 5, MITM resistance 5, simplicity 4
(higher = simpler), debuggability/support 3, performance 2. Max 95.

| Option | Privacy | MITM | Simple | Debug | Perf | Total |
|---|---|---|---|---|---|---|
| TLS + device-signed commands | 2 | 5 | 4 | 5 | 5 | **76** |
| TLS only | 2 | 4 | 5 | 5 | 5 | 75 |
| Full E2E (Noise, relay-blind) | 5 | 5 | 2 | 2 | 4 | 72 |

Winner: **TLS + device-signed commands**, narrowly. Honest reasoning: the
agent endpoint already holds the user's data by design, so E2E mainly
defends against relay compromise while costing real complexity and
supportability. It stays on the roadmap; if the relay ever becomes
third-party infrastructure, this matrix flips and E2E ships first.

## M9. Distribution and updates

Weights: capability freedom (arbitrary exec must be allowed) 5, install
trust 5, update reliability 4, reach on any PC 4, cost/effort 3. Max 105.

| Option | Capability | Trust | Update | Reach | Cost | Total |
|---|---|---|---|---|---|---|
| Signed direct installer (NSIS) + Tauri updater | 5 | 4 | 5 | 5 | 3 | **94** |
| Unsigned direct installer | 5 | 1 | 5 | 5 | 5 | 85 |
| Microsoft Store (MSIX) | 2 | 5 | 5 | 3 | 3 | 76 |

Winner: **signed direct installer**. The Store's sandbox fights the app's
core function; unsigned loses on SmartScreen trust with strangers.

## M10. Offline / degraded mode — DRAFT OVERTURNED

Weights: works for any user (no prerequisites) 5, reliability 4, dev
effort 3 (higher = less), degraded latency 3. Max 75.

| Option | Any user | Reliability | Effort | Latency | Total |
|---|---|---|---|---|---|
| Relay store-and-forward | 5 | 4 | 5 | 2 | **62** |
| LAN direct mode | 2 | 3 | 2 | 5 | 43 |
| Git queue fallback (draft v0.1 pick) | 1 | 4 | 4 | 1 | 36 |

Winner: **relay store-and-forward**. The git fallback requires git, a
GitHub account, and a credential dance — fine for Darek's own dev rig
(where it stays available), disqualifying for a stranger's PC. The draft
was wrong for the product and v0.2 removes it.

## M11. Capability channel order

Weights: efficiency 5, reliability 5, coverage 4. Max 70.

| Order | Efficiency | Reliability | Coverage | Total |
|---|---|---|---|---|
| CLI/API → script → MCP → UIA → vision (draft) | 5 | 4 | 5 | **65** |
| UIA second (GUI early) | 3 | 3 | 5 | 50 |
| MCP first | 3 | 3 | 3 | 42 |

Winner: **the draft's order**. Programmatic channels first because they
are exact and fast; pixels last because they are neither.

## M12. Competitive: best AI-to-PC connector

Scored 2026-11-16, after the scenario pass. The design as specified
(v0.2, then v0.3 with the scenario additions) against what a user can
actually get today. Criteria are what define this product category.
Weights: channel breadth 5, safety (approvals/audit/undo) 5, reach
(control from anywhere, any device) 4, idle cost 4, non-dev UX 4,
playtest/visual verification 4, multi-device 3, maturity today 2.
Max 155.

| Option | Breadth | Safety | Reach | Idle | UX | Playtest | Multi | Maturity | Total |
|---|---|---|---|---|---|---|---|---|---|
| Muse PC v0.3 (this design) | 5 | 5 | 5 | 5 | 4 | 5 | 5 | 1 | **143** |
| Muse PC v0.2 (pre-scenario pass) | 5 | 4 | 5 | 5 | 4 | 5 | 2 | 1 | 129 |
| TeamViewer + a human operator | 4 | 2 | 5 | 3 | 3 | 3 | 3 | 5 | 105 |
| Claude Code, installed locally | 3 | 3 | 1 | 5 | 2 | 2 | 1 | 5 | 83 |
| ChatGPT Agent (cloud VM) | 1 | 3 | 3 | 5 | 4 | 1 | 1 | 4 | 83 |
| Backseat/Cline git bridge | 2 | 2 | 4 | 2 | 2 | 1 | 1 | 3 | 65 |

Reading it honestly: the only row where Muse PC loses is maturity —
it is a design, the others exist. TeamViewer + human is the real
incumbent and scores second because a human at a keyboard can do
almost anything; it has no agent, no approvals model, no audit, and
it does not scale past one human's attention. Claude Code is the
strongest developer tool here and still scores 83: superb in a
terminal, but it has no productized GUI/vision stack, no
anywhere-reach, no undo journal, and no non-dev path. The scenario
additions (A1-A12) are worth +14: undo/guardrails complete the
safety row, multi-device routing fixes the weakest v0.2 row.
Conclusion: as specified, v0.3 is the best AI-to-PC connector design
in this field; the gap to close is shipping it, not redesigning it.

## M13. Sandbox technology (for the A7 sandbox channel)

Weights: isolation 5, startup speed 4, fidelity (GPU/apps just work)
4, dev effort 3 (higher = less), cost 3. Max 95.

| Option | Isolation | Speed | Fidelity | Effort | Cost | Total |
|---|---|---|---|---|---|---|
| Windows Sandbox | 4 | 5 | 3 | 5 | 5 | **82** |
| Host + approvals + change journal | 1 | 5 | 5 | 5 | 5 | 75 |
| Hyper-V VM | 5 | 2 | 4 | 2 | 4 | 67 |

Winner: **Windows Sandbox** where available (Pro/Enterprise/Education
editions). Windows Home has no Sandbox, so the product ships a
fallback chain: Sandbox → a maintained VM image (VirtualBox) →
host-with-journal. Isolation purists get the VM; nobody gets nothing.

## M14. Main window layout

Weights: approvals/status always visible 5, chat prominence 4, small
screen fit 4, stranger learnability 4, dev effort 3 (higher = less).
Max 100.

| Option | Visible | Chat | Small | Learn | Effort | Total |
|---|---|---|---|---|---|---|
| Chat center + slim nav + right console rail (collapses to bottom sheet under 900px) | 5 | 5 | 4 | 4 | 3 | **86** |
| Tabs (chat / console / devices as tabs) | 2 | 5 | 5 | 5 | 5 | 85 |
| Console-first dashboard, chat as a tab | 5 | 2 | 3 | 3 | 3 | 66 |
| Two separate windows | 4 | 4 | 2 | 2 | 2 | 58 |

Winner: **chat center, console rail right**. Tabs lose by one point
and the point is the product's trust core: an approval hidden behind
a tab is an approval that gets missed. The rail's responsive
collapse is what keeps the small-screen score at 4.

## M15. Visual style direction

Weights: trust/professional feel 5, brand distinctiveness 4, fit with
the embedded Muse chat 4, dev cost 3 (higher = cheaper),
accessibility maturity 3. Max 95.

| Option | Trust | Distinct | Fit | Cost | A11y | Total |
|---|---|---|---|---|---|---|
| Signal: custom branded (warm dark, signal orange) | 4 | 5 | 5 | 3 | 3 | **78** |
| Fluent-native (pure Windows 11 look) | 5 | 2 | 3 | 5 | 5 | 75 |
| Pro-tool minimal (Linear/Raycast school) | 4 | 3 | 4 | 3 | 3 | 66 |
| Playful consumer | 2 | 4 | 2 | 2 | 3 | 49 |

Winner: **Signal custom**, built on accessible primitives (M20) so
the a11y score is borrowed, not hoped for. Native Fluent surfaces
remain where the OS owns them (file pickers, context menus, UAC).

## M16. Theme strategy

Weights: user comfort 4, showcase quality 4, accessibility 4, design
effort 3 (higher = less). Max 75.

| Option | Comfort | Showcase | A11y | Effort | Total |
|---|---|---|---|---|---|
| System-follow, both themes designed, dark is the reference | 5 | 4 | 5 | 2 | **62** |
| Dark only | 3 | 5 | 3 | 5 | 59 |
| Light only | 3 | 3 | 5 | 5 | 59 |

Winner: **system-follow**, dark designed first and used in all
product imagery; light is a full token swap, not an afterthought.

## M17. Typography

Weights: readability 5, code/log rendering 4, brand character 3,
Windows reliability 3, size cost 2 (higher = smaller). Max 85.

| Option | Read | Mono | Brand | Reliable | Size | Total |
|---|---|---|---|---|---|---|
| Inter + JetBrains Mono (bundled) | 5 | 4 | 4 | 4 | 3 | **71** |
| Segoe UI Variable + Cascadia Code (system) | 4 | 5 | 2 | 5 | 5 | 71 |

Tie at 71, broken on a stated product goal: cross-platform
consistency. The same faces ship on the future Mac build; system
fonts cannot follow. Winner: **Inter + JetBrains Mono**.

## M18. Accent and status color

Weights: distinctiveness 4, dark-mode contrast 4, trust 4, status
semantics safety 4. Max 80.

| Option | Distinct | Contrast | Trust | Semantics | Total |
|---|---|---|---|---|---|
| Signal orange accent | 5 | 4 | 4 | 4 | **68** |
| Violet accent | 4 | 4 | 3 | 4 | 60 |
| Windows blue accent | 1 | 4 | 5 | 4 | 56 |

Winner: **signal orange** as the brand accent. Status is never
carried by color alone in any option: every state pairs color with
an icon and a text label (LIVE, PAUSED, NEEDS YOU), which is what
keeps the semantics score at 4 across the board.

## M19. Approvals and notifications UX

Weights: unmissable 5, low interruption 4, auditability 4, works
while minimized 4. Max 85.

| Option | Unmissable | Interrupt | Audit | Minimized | Total |
|---|---|---|---|---|---|
| Console approval cards + tray badge + optional OS toast | 4 | 5 | 5 | 5 | **80** |
| Modal dialogs | 5 | 1 | 3 | 3 | 53 |
| Approvals in chat only | 2 | 4 | 4 | 2 | 50 |

Winner: **cards in the console**, badge on the tray, toast when
minimized. Modals survive for exactly one job: confirming a
destructive action the user themselves initiated.

## M20. Component system

Weights: design-language fit 5, accessibility built-in 5, build
speed 4, bundle size 3 (higher = smaller), long-term ownership 3.
Max 100.

| Option | Fit | A11y | Speed | Size | Own | Total |
|---|---|---|---|---|---|---|
| Radix primitives + custom Signal styling | 5 | 5 | 4 | 4 | 4 | **90** |
| Fluent UI React | 2 | 5 | 5 | 2 | 3 | 70 |
| Fully custom from scratch | 5 | 2 | 1 | 5 | 5 | 69 |

Winner: **Radix + custom styling**. Fluent fights the design
language; from-scratch fails accessibility, the one place a
stranger-facing product cannot improvise.
