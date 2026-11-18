# SPEC — Phase 3 slice: GUI basics (UIA snapshot + screenshot)

Date: 2026-11-18. Base: master e036211 (signing + persistence merged,
native chat pane, PREVIEW capability fix, Windows CI live).
Design authority: DESIGN.md capability stack levels 4 (structured
GUI via UI Automation) and 5 (visual GUI, capture half only in this
slice; SendInput actions are a later slice).

## Scope

Two new device capabilities, both behind a new `gui` permission
tier (default **Ask**), both travelling through the existing
signed/approval/audit machinery exactly like exec and file ops:

1. **UIA snapshot**: the UI Automation element tree of the
   foreground window (fall back to the desktop root if no
   foreground window), as JSON.
2. **Screenshot**: full virtual desktop captured to PNG,
   downscaled to a max width (default 1280), base64 in the reply.

Out of scope: input injection (click/type), per-window capture,
DXGI (GDI BitBlt is the v1 mechanism), playtest subsystem, console
UI for these (CLI only this slice).

## Protocol (link-core protocol.rs, additive variants)

- `UiaSnapshot { id, max_nodes: Option<u32> }` (client -> device)
- `UiaTree { id, json: String, node_count: u32, truncated: bool }`
- `Screenshot { id, max_width: Option<u32> }`
- `ScreenshotData { id, png_b64: String, width: u32, height: u32 }`

Node JSON shape (stable, documented in the evidence file):
`{name, control_type, automation_id, class_name, rect:[x,y,w,h],
enabled, offscreen, children:[...]}`. Default cap 400 nodes,
`truncated=true` when the cap cuts the walk.

## Implementation notes (binding)

- New module `gui.rs` in link-core. Windows code behind
  `#[cfg(windows)]`; other platforms return a clean
  `Error { message: "gui not supported on this platform" }`.
- Windows deps: `windows` crate (Win32_Foundation,
  Win32_UI_Accessibility, Win32_Graphics_Gdi,
  Win32_UI_WindowsAndMessaging, Win32_System_Com) and `image`
  (png only) for encoding. Add them as target-gated deps of
  link-core so Linux builds do not pull them.
- UIA and GDI run inside `tokio::task::spawn_blocking` with COM
  initialized on that thread (UIA is COM; never call it from async
  worker threads directly).
- Tier key `gui` added to tiers (defaults Ask), capability string
  `"gui"` in approval requests and audit lines.
- Audit records counts only: node_count/truncated for snapshots,
  width/height/byte size for screenshots. Never tree content,
  never image data.
- CLI: `muse-link uia [--max-nodes N]` prints the tree JSON;
  `muse-link shot [out.png] [--max-width N]` writes the PNG
  (default `screenshot.png`) and prints dimensions + bytes.

## Criteria (all must PASS with evidence)

- **P1** VM gates: offline desktop-excluded copy build exit 0;
  existing live suite still PASS (19/19) plus new Linux behavior:
  keyed client sends UiaSnapshot and Screenshot to a Linux device,
  both return the clean unsupported-platform error, no panic,
  process stays up.
- **P2** Windows compile: GitHub Actions `build-windows` run on
  the merged master is green (this is the Windows gate while the
  PC is off; the gui module must actually compile for Windows).
- **P3** Tier gating: with `gui` tier Never, both requests are
  refused before execution and audited as denied; with Ask, a
  screenshot request holds for approval and completes after a
  signed approve (Linux: completes with the platform error AFTER
  approval, proving the gate order); unsigned gui requests are
  refused once a client pin exists (signing parity with exec).
- **P4** No content leakage: audit logs from the P1/P3 runs
  contain no base64 image data and no UIA node names (grep
  evidence); relay state and pairing files unchanged in shape.
- **P5** CLI: `muse-link uia` and `muse-link shot` against the
  Linux stack exit nonzero with the platform error on stderr and
  no stack trace; `--help` text lists both subcommands.
- **P6 (deferred, named honestly)** On-PC proof: with the PC on,
  a snapshot of a real window returns its actual tree and a
  screenshot PNG opens showing the desktop. This criterion is
  NOT passable in this build round and must be reported as
  NOT DONE until run on DAREK225.

## Execution

Coordinator contract per local_coordinator_ops: fresh worktree +
branch `agent/20261118-muse-pc-phase3`, lock file with heartbeat,
terminal state awaiting-merge or failed, evidence file
PHASE3_EVIDENCE.md with per-criterion transcripts and exit codes.
Parent re-runs P1/P3/P4/P5 locally and reads the CI run for P2
before merging. `git add` explicit paths only.
