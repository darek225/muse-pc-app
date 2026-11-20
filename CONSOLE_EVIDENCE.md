# Console Fix Evidence — Tiers Panel GUI Row + Approval Surfacing

Branch: `agent/20261119-console-tiers-approvals` (base master `0cefccc`)
Fix commit: `159072a` — fix(console): dynamic tiers incl. gui + always-visible approval strip
Terminal state: **awaiting-merge** (coordinator-verified; not merged)

Both defects were found live on the user's PC on 2026-11-19. The fix is
UI-only: `git diff 0cefccc..159072a --stat` touches only
`app/ui/src/App.tsx` and `app/ui/src/styles.css`. No Rust changed, so the
Phase 3 suite gate does not apply (per slice contract); link-core sanity is
instead covered by the Windows CI cargo compile gate (see Gates).

## Defect 1 — Tiers panel has no GUI row

What was wrong (all in `app/ui/src/App.tsx`, pre-fix line numbers):

- The Rust side was never the problem: `Capability::Gui` exists
  (`app/crates/link-core/src/tiers.rs:20-27`, `as_str` = `"gui"`),
  `get_tiers` returns the full map including `"gui":"ask"`, and the desktop
  `set_tier` command accepts any capability string via
  `Capability::from_str` (`app/crates/desktop/src/main.rs:94-109`).
- The UI discarded it: `interface TiersState` was a fixed shape
  `{exec, file_read, file_write}` (App.tsx:34-38); the `get_tiers` load
  merged only those three keys out of the returned map (App.tsx:169-178);
  both tier UIs hardcoded the same 3-row list — the Display 01 tiers view
  (App.tsx:428-455) and Panel B "Panel 04 — Tiers" (App.tsx:539-565). The
  user could see exec/file tiers set to Allow and had no way to change the
  gui tier from the console at all.

Fix (App.tsx, commit 159072a):

- `TiersState` is now `Record<string, TierValue>`, seeded with
  `{exec: ask, file_read: allow, file_write: ask, gui: ask}`.
- The `get_tiers` load merges the full returned map
  (`setTiers((prev) => ({ ...prev, ...t.map }))`); no key is dropped.
- A shared `TierRows`/`TierSeg` component pair renders both tier UIs from
  the map, so the two surfaces cannot diverge. Order: canonical
  exec, file_read, file_write, gui first (labels EXEC, FILE READ,
  FILE WRITE, GUI); any further keys in the map follow, labeled by the
  uppercased key with underscores as spaces. Each row keeps the existing
  Allow/Ask/Never segmented control through the existing `set_tier`
  invoke; `updateTier` now takes a string capability.

## Defect 2 — GUI approval request never visibly popped up

What was wrong, end to end (file/line level):

- The plumbing was intact. link-core emits
  `DeviceEvent::ApprovalRequested` when a request gates
  (`app/crates/link-core/src/device.rs:410`); the desktop forwards every
  device event to the frontend with `handle.emit("device-event", ev)`
  (`app/crates/desktop/src/main.rs:315-323`);
  `app/crates/desktop/capabilities/default.json` grants
  `core:event:allow-listen`; the UI's `listen("device-event")` handler
  appended the request to `approvals` state and the startup path loaded
  `pending_approvals` once (pre-fix App.tsx:162-167, 184, 237-252).
- The surfacing failed at presentation. Pending slips rendered in exactly
  one place: the bottom of the right rail (pre-fix App.tsx:573-607),
  after the railhead, readouts, Panel 02 devices, the job ticket, and the
  Panel 04 tiers panel. `.rail` is a fixed-height column with
  `overflow-y: auto` (`app/ui/src/styles.css`, `.rail` rules), so at the
  default 780px window the slip landed below the rail's fold. No header,
  nav, or badge anywhere else in the UI signals a pending approval, and
  the center Display 01 was showing the chat view. The request was in the
  DOM; nothing a user would look at changed.
- Expiry erased the trace. The approval timeout defaults to 120s
  (`app/crates/desktop/src/main.rs:298-301`, `MUSE_APPROVAL_TIMEOUT_S`).
  On timeout link-core emits `ApprovalResolved` with
  `decision: "timeout"` (`app/crates/link-core/src/device.rs:486-494`),
  and the UI handler simply filtered the slip out of state (pre-fix
  App.tsx:253-258). The only trace was one line in the record list,
  which is capped at 6 entries (pre-fix App.tsx:146) at the bottom of
  the same rail.
- No recovery path: pending approvals were loaded once at startup, so a
  live event missed for any reason (listener timing, WebView reload)
  stayed invisible until app restart.

Fix (App.tsx + styles.css, commit 159072a):

1. Slips moved (not duplicated; the rail copy is deleted) into a new
   `.approval-strip` rendered directly under the header plate and above
   the `.body` row (App.tsx:510 ff.), visible regardless of the active
   Panel A view and regardless of rail scroll position. Same slip
   content and the same three actions (APPROVE ONCE / ALWAYS / DENY)
   through the existing `decide_approval` path. The strip is
   `flex: 0 0 auto`, capped at `max-height: 45vh` with its own scroll
   (styles.css, `.approval-strip`).
2. Header indicator: while any approval is pending, the plate's etch
   line shows `· 1 APPROVAL PENDING` / `· N APPROVALS PENDING`
   (App.tsx:503).
3. Resync: a dedicated effect re-invokes `pending_approvals` every 3s
   while in Tauri (App.tsx:438, `setInterval(poll, 3000)`) and replaces
   the approvals state with the core's list, so a missed live event
   self-heals within one interval.
4. Expired trace: an `approval_resolved` event with
   `decision === "timeout"` moves the slip into an `expired` list
   (approval_id, capability, detail, time) rendered in the same strip
   as muted `.slip.expired` slips labeled `EXPIRED — <CAPABILITY>` with
   a DISMISS button; the list is capped at the 3 most recent and entries
   are deduplicated by approval_id. A slip that disappears from the
   core's pending list during resync without a resolved event is also
   recorded as expired, except ids decided locally (tracked in
   `decidedLocallyRef` on successful `decideApproval`), so the user's
   own decisions are never double-reported as expiries. Known nuance:
   if a request is decided from another surface (e.g. the CLI) in the
   same 3s window in which its resolved event is missed, the resync
   path can label that trace EXPIRED; the trace is still recorded,
   only the label can be wrong in that rare race.

## Gates

- UI production build (worker): `cd app/ui && npm install && npm run build`
  SUCCESS; the build script is `tsc -b && vite build`, so it typechecks.
  Independently re-run by the coordinator in the worktree: `npm run build`
  exit 0, `✓ built in 11.95s`, dist emitted (index js 159.39 kB).
- Windows CI: run **44659869395** (`build-windows`, dispatched against the
  branch because the workflow auto-triggers only on master pushes),
  headSha `159072ae2560ac3d5c8047255041585786e0a729` = branch tip.
  Coordinator-verified via `gh run view`: status completed,
  conclusion **success** (all steps incl. cargo compile gate and NSIS
  bundle).
- Phase 3 suite: **not applicable / skipped per contract** — the diff
  touches no Rust (`git diff 0cefccc..159072a --stat`: only
  `app/ui/src/App.tsx`, `app/ui/src/styles.css`). No `package-lock.json`
  change was needed.
- Diff scope: UI-only, confirmed by coordinator from the fetched branch.

## Not claimed

Final visual confirmation happens on the user's PC after install: that
the GUI row appears in Panel 04 / Display 01 tiers with a working
Allow/Ask/Never control, and that a fresh GUI approval appears in the
strip under the header (and leaves an EXPIRED slip on timeout) in the
installed build. That check is owed after merge + install; nothing in
this evidence asserts it.
