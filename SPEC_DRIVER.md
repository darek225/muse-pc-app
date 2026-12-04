# SPEC: Persistent drivers for Muse PC

Authorized by Darek 2026-12-03 (persistent driver slice): long
interactive sessions (a resident Blender, a resident CPython
attached to SolidWorks) must be addressable through the link as
request/response conversations, not one-shot batch jobs.

## Current state (verified in code, do not rebuild)
link-core/src/procs.rs already provides proc_start (piped
stdin), proc_write (appends a newline at the CLI layer),
proc_tail (ring buffer, newest 2000 lines / 512 KB,
drop-oldest), proc_kill (verified tree kill), and
started_at/last_output_at metadata. jobs/blender_render.py and
jobs/blender_model.py are one-shot batch drivers (params JSON ->
subprocess), NOT resident. The CLI (app/crates/cli, binary
muse-link) opens one relay connection per invocation and matches
responses by message id.

## Objective — a resident driver protocol on top of procs
Wire protocol between client and a resident driver proc: the
driver prints a ready line on startup and then, for each request
line on stdin (one JSON object), prints exactly one response
line on stdout: the sentinel `@@DRIVER@@ ` followed by a JSON
object `{"id": <echoed id>, "ok": bool, ...}`. Requests:
`{"id": <int>, "op": <string>, ...}`. Non-driver stdout noise
(Blender banners etc.) never carries the sentinel, so the client
filters by sentinel + id.

1. **link-core driver module** (app/crates/link-core/src/driver.rs,
   exported from lib.rs):
   - `pub const SENTINEL: &str = "@@DRIVER@@ ";`
   - `pub fn encode_request(id: u64, op: &str, extra: serde_json::Value) -> String`
     — one JSON line (no trailing newline; proc_write adds it).
   - `pub fn find_response(lines: &[String], id: u64) -> Option<serde_json::Value>`
     — first line starting with SENTINEL whose JSON parses and
     whose "id" equals id.
   - Unit tests in the repo's existing style: sentinel
     filtering, noise lines ignored, wrong-id ignored, malformed
     JSON skipped, encode round trip.

2. **CLI subcommands** (app/crates/cli/src/main.rs; a `driver`
   group normalized like the `proc` group, plus usage text):
   - `muse-link driver start -- <cmd...>` — starts the full
     device command line after `--` via the existing proc_start
     path, then waits (same connection) for the ready line: poll
     proc_tail until a line containing `"ready":true` with the
     sentinel appears (timeout 120s), print
     `driver_ready proc_id=<id>`; exit nonzero on timeout.
     (The caller composes the command; the VM-side wrapper knows
     the PC paths.)
   - `muse-link driver call <proc_id> <request-json> [--timeout-ms N]`
     (default 60000): on ONE connection: assign id = a fresh
     random u64, send ProcWrite with encode_request(...), then
     poll ProcTail (lines=2000) every 150 ms until find_response
     matches or timeout. Print ONLY the response JSON object to
     stdout. Exit 0 if the response's "ok" is true, 3 if ok is
     false, 4 on timeout, 5 if the proc is not found/exited
     before answering (checked via the tail result's
     found/status fields). The request JSON supplies op + fields
     but NOT id (the CLI assigns and injects it); documented in
     usage.
   - `muse-link driver stop <proc_id>` — proc_kill path, print
     its result.

3. **jobs/blender_driver.py** (stdlib-only; runs INSIDE Blender:
   `blender -b --python jobs/blender_driver.py -- <workdir>`):
   - On start: print sentinel +
     `{"id":0,"ok":true,"ready":true,"driver":"blender","blender_version":<bpy.app.version_string>,"workdir":<dir>}` flushed.
   - Loop over sys.stdin lines; parse JSON; dispatch ops; after
     each, print sentinel + response JSON, flushed. Ops:
     - ping -> {ok, pong:true, objects: len(bpy.data.objects), file: bpy.data.filepath}
     - exec {code} -> exec in a persistent namespace dict seeded
       with bpy (and mathutils Vector); capture the snippet's
       stdout via contextlib.redirect_stdout into a buffer; if
       the namespace has a variable `result` set by the snippet,
       include it JSON-serialized if possible else its repr under
       "result"; clear `result` before each exec. On exception:
       {ok:false, error: str, traceback: last lines}. Include
       captured prints under "stdout" (truncate 4000 chars).
     - eval {expr} -> eval in the same namespace; serialize value
       or repr.
     - open {path} -> bpy.ops.wm.open_mainfile; respond with
       object count.
     - save {path} -> bpy.ops.wm.save_as_mainfile.
     - preview {path, width=320, samples=4} -> set scene render
       resolution to width x width*0.85, engine: keep scene
       engine but if CYCLES set samples; render write_still to
       path; respond {ok, preview: path}. Restore original
       resolution afterwards.
     - shutdown -> respond ok, flush, break loop, exit 0.
     - unknown op -> {ok:false, error:"unknown op"}.
   - Blender 4.2 and 5.2 APIs only. The whole loop is wrapped so
     a bad line never kills the driver (respond ok:false parse
     error and continue). Blender background mode prints its own
     lines to stdout; that is expected noise the client filters.

4. **jobs/pycom_driver.py** (stdlib-only CPython; same wire
   protocol):
   - Ready line with driver:"pycom", python version.
   - Ops: ping, exec, eval (same namespace semantics as above,
     minus bpy), plus:
     - sw_attach {} -> try win32com.client.GetActiveObject("SldWorks.Application");
       if win32com is unavailable or no running instance:
       {ok:false, error:"...", attached:false} as DATA (never
       raise, never launch SolidWorks — GetActiveObject only).
       On success keep the object in the namespace as `sw` and
       respond {ok:true, attached:true, revision: sw.RevisionNumber()
       if callable}.
     - sw_info {} -> if not attached, error data; else
       {ok, active_doc: title + doc type} using sw.ActiveDoc
       (GetTitle, GetType); guard every COM call in try/except.
   - win32com is imported lazily inside sw_attach only, so the
     driver runs fine on the VM for tests.

5. **Protocol suite** tests/protocol/run_tests_driver.sh,
   cloned in shape from run_tests_jobs.sh (same start_stack
   helpers style): D1-D6 below against the local stack with the
   pycom driver. Prints PASS:/FAIL: per check + SUMMARY; exit =
   FAIL count.

## Design notes (as built)
- `driver start` passes timeout_s=0 on ProcStart: the proc-start
  CLI default (300s) would reap a resident driver mid-session;
  procs.rs treats 0 as no timeout. The driver is stopped
  explicitly via `driver stop` / proc_kill.
- encode_request never lets `extra` override the assigned `id`
  or `op` routing fields.
- `driver call` treats a failed ProcWrite (unknown/exited proc)
  as exit 5, the same class as a proc that exits before
  answering.

## Rails
- Drivers ride the existing proc capabilities (Capability::Exec
  for proc_start/proc_write/proc_tail/proc_kill); tiers,
  approvals and audit are unchanged. proc_write audit still logs
  byte count only, never content — driver request bodies inherit
  that.
- No protocol.rs changes: the driver protocol lives entirely in
  the proc's stdin/stdout payload.
- Stdlib-only Python for both drivers (Blender's bundled Python
  and plain CPython); no new Rust dependencies.

## Success criteria (evidence required)
- D1: Suite: start the pycom driver via `muse-link driver
  start` against the local stack; ready line seen
  (driver_ready proc_id printed, exit 0).
- D2: Suite: ping round trip via `driver call` returns ok:true.
- D3: Suite: exec sets a namespace var (x=41), eval returns 41,
  then exec x+=1, eval returns 42 (persistence across calls).
- D4: Suite: error as data: eval of an undefined name returns
  ok:false (CLI exit 3) and the driver stays alive (subsequent
  ping ok).
- D5: Suite: sw_attach on the VM (no win32com/SW) returns
  ok:false with attached:false, driver alive.
- D6: Suite: driver stop kills the proc (proc list shows
  exited; a later call exits 5).
- Unit: `cargo test -p link-core --offline` passes (existing 33
  + new driver tests).
- Build: `cargo build --offline -p link-core -p relay -p agent
  -p cli` clean (full-workspace build needs the desktop crate's
  GTK libs, absent on this VM; Windows CI covers the workspace).
- CI: build-windows.yml on the branch succeeds.
- L1 (LIVE, coordinator's PC phase): Blender driver on the PC —
  start via the link against the PC's Blender (4.2 and/or 5.2),
  ping reports the real blender_version, exec builds a cube,
  eval reads it back, preview writes a PNG that is pulled via
  file_read and inspected, shutdown exits cleanly.
- L2 (LIVE, coordinator's PC phase): pycom driver on the PC with
  SolidWorks running — sw_attach answers attached:true with a
  revision, sw_info reports the active document; with
  SolidWorks closed, sw_attach answers attached:false data and
  the driver stays alive.

## Out of scope
- Deploying to the PC or any live link test (the coordinator
  runs the PC phase; L1/L2 above are marked for it).
- Multiple drivers multiplexed over one proc, or driver
  discovery/registry beyond proc_list.
- Streaming responses (one request = exactly one response line).
- Launching SolidWorks from the driver (GetActiveObject only).
- Changes to the one-shot batch drivers (blender_render.py,
  blender_model.py).

## Execution limits
- Branch `agent/20261203-persistent-driver`, fresh worktree,
  coordinator never merges, `git add` explicit paths only.
- Evidence: DRIVER_EVIDENCE.md at branch repo root, per-criterion
  PASS/FAIL with excerpts and counts; L1/L2 marked DEFERRED to
  the coordinator's PC phase.
- If a gate fails twice, diagnose to mechanism, fix, and record
  it in DRIVER_EVIDENCE.md.
