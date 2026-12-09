# Muse PC

A standalone Windows app that gives Muse a full, permissioned link to a PC, and puts the Muse chat on that PC. One install, one tray icon, one pause button. It is built for Muse specifically, not as a generic agent bridge.

The cloud agent thinks; the PC app acts. The goal is simple: let Muse do anything on the PC that a good engineer sitting at the keyboard could do, through whichever channel does it best, and cost essentially nothing while idle.

Built and in daily use. It is how my agent runs my laptop: builds, renders, long jobs, and GUI work, from anywhere.

## How it connects

- Event-driven WebSocket relay (Cloudflare Worker + Durable Object), so the PC is reachable from anywhere with no inbound ports and nothing to configure.
- Outbound port 443 only. Works behind NAT, home routers, and corporate firewalls.
- Roughly 0% CPU while idle. No polling.

## What the agent can do, in the order it prefers

1. CLI and API calls
2. Scripting (PowerShell, Python)
3. MCP, hosted both ways
4. Structured GUI control through Windows UI Automation
5. Raw mouse and keyboard input (SendInput), batched up to 50 steps under one approval

Plus: screenshots, window management, and long-job supervision with per-process output buffers, stdin, and recovery after drops. A disconnect is treated as a bug, not an event: the link reconnects and running work resumes or falls back, it does not stall.

## Permission model

- Approval cards for consequential actions, decidable from any signed-in surface.
- A full audit log of what the agent did. Typed text is never audited.
- Credentials are filled at the point of use by a secure vault endpoint on approval. The agent never sees or logs password values.
- One pause button stops everything.

## Repo layout

- `DESIGN.md` — the full design (v0.3), settled by weighted decision matrices in `DECISION_MATRICES.md`
- `app/` — the Tauri desktop app
- `cloud-relay/` — the Cloudflare relay (Worker + PairRoom Durable Object)
- `tests/protocol/` — the protocol test suites, with `RECOVERY.md`
- `SPEC_*.md` and `*_EVIDENCE.md` — specs and the evidence each build phase produced

## Status

Working software, used every day on a real machine (Windows 11, RTX 4070 laptop). Windows 10 1809+ and Windows 11, x64 and ARM64. No administrator rights, no prerequisites.
