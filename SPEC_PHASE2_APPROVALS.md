# Task Spec: 20261116-phase2-approvals - Approval flow wired to Ask tier

- **Task ID:** 20261116-phase2-approvals
- **Requested by:** Darek (chat, 2026-11-16, "Keep working" on Muse PC Phase 2)
- **SDLC stage:** build
- **Autonomy level:** L3 (reversible, tested, branch-local; no publish/spend)
- **Repo / workspace:** ~/workspace/muse-pc-app (private darek225/muse-pc-app)

## Objective
An Ask-tier request no longer refuses instantly. It creates a relay-level
approval object, surfaces it in the desktop console AND to any connected
client, waits for a decision (approve once / approve always / deny), and
only then proceeds or refuses. Decisions are audited on-device.

## Why
Phase 2 headline item (DESIGN.md section 11). It unblocks the product
defaults: exec and file_write default to Ask, so without approvals the
product can do neither out of the box.

## Inputs
- DESIGN.md sections 6, 7, 10 (A10), 13 (approvals anywhere)
- Existing code: app/crates/link-core (protocol, tiers, device),
  relay, cli, agent, desktop, app/ui

## Outputs (named artifacts)
- protocol: `approval_request` / `approval_decision` frames
- link-core device: pending-approval registry shared by network and
  local (Tauri) decision paths; timeout; tiers persistence on
  approve-always
- relay: forwards approval_request device->clients (existing generic
  path); queues approval_decision client->device when offline
- cli: prints approval requests while waiting; `approve [--always]
  <id>` and `deny <id>` subcommands
- desktop: `pending_approvals` + `decide_approval` Tauri commands
- ui: authorization slip card (approve once / always / deny) in the
  Signal console
- README verification section updated

## Success criteria (numbered, testable, written before the build)
1. With default tiers (exec=Ask), `muse-link exec 'echo hi'` does NOT
   run until an approval arrives; the waiting CLI prints the approval
   id, capability and command.
2. `muse-link approve <id>` from a second client connection causes
   the held exec to run, stream output, and exit with the command's
   exit code.
3. `muse-link deny <id>` causes the held exec to refuse; CLI exits
   non-zero with a denial message; command never ran (no side effect).
4. `muse-link approve --always <id>` runs the held exec AND persists
   exec=Allow in the device tiers.json; a second exec runs with no
   approval round-trip.
5. No decision within the approval timeout (env-configurable,
   default 120s) refuses the request and audits `approval_timeout`.
6. Device audit log records approval_requested, approval_approved /
   approval_denied (with scope once|always), and the resulting
   exec_start/exec_done or exec_refused.
7. Desktop console path: the same pending registry is exposed via
   Tauri (`pending_approvals`, `decide_approval`) and the UI renders
   an approval card from the `approval_requested` device event;
   `npm run build` passes for the UI and `cargo build` passes for the
   whole workspace (VM: all crates except desktop, which needs
   Windows/WebKit; desktop code must at least `cargo check` where the
   platform allows, else be syntactically minimal and reviewed).
8. Existing Phase 1 behaviors still pass: state query, Allow-tier
   exec streaming, pause refusing exec, file write shadow copy.

## Out of scope / boundaries
- OAuth + Ed25519 device keys (separate Phase 2 slice; dev token stays)
- Hosted Cloudflare relay (needs Darek's Cloudflare call/account)
- Chat embed (separate slice)
- No changes to DESIGN.md decisions; no publish, no spend

## Tools allowed
- cargo, npm in the workspace; git with explicit-path staging

## Execution limits
- Max retries: 3 per approach
- One writer: main agent builds; a separate agent evaluates

## Failure path
- Rollback: git revert of the slice commit
- Escalate: blockers needing Darek (Cloudflare, signing) stay parked

## Evidence required for completion
- Live VM-local run transcript covering criteria 1-6 + 8
- Audit log excerpt from the device data dir
- cargo build + UI build output

## Evaluation (filled by a different agent than the builder)
- Evaluator: subagent, after build
- Criteria results: pending
