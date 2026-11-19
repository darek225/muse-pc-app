# SPEC: Long-job supervision for Muse PC

Authorized by Darek 2026-11-18 ("Yes that's a better idea"), after
his critique: long agentic work (Blender renders) must not be
fire-and-forget blind waiting.

## Current state (verified in code, do not rebuild)
link-core/src/procs.rs already streams: proc_start spawns through
the exec shell path, pipe readers emit ProcOutput frames live,
ProcDone fires at exit, entries persist in the table for proc_list,
proc_kill works. The gaps below are what make it *supervised* work
instead of a live-but-fragile stream.

## Objective — close five gaps
1. **Output retention + replay.** Per-proc ring buffer on the
   device: last 2000 lines (or 512 KB, whichever first) retained
   after exit. New request `proc_tail {proc_id, lines}` returns
   status + the retained tail. A client that disconnects mid-job
   (relay hiccup, client restart) can reattach and recover the
   record instead of losing everything after the gap.
2. **Stuck-detection metadata.** proc_list entries gain:
   started_at (unix ms), last_output_at (unix ms, null if none),
   exit_code (null while running). "Running but silent for 20 min"
   must be visible at a glance.
3. **ProcDone durability.** The done record (exit code + final
   output timestamp) is part of the retained entry from (1), so a
   completion that fires while no client is connected is still
   discoverable via proc_list/proc_tail afterwards. (Relay-level
   queueing of the live ProcDone frame is unchanged.)
4. **`proc_write {proc_id, data}`** — stdin write for procs that
   take input (shells, REPLs, ffmpeg). Data is text; audit logs
   byte count only. Same exec capability tier as proc_start.
5. **Blender driver convention (the acceptance shape).** A driver
   script asset (jobs/blender_render.py in the repo, run on the PC
   via proc_start) that:
   - takes a params JSON (scene file, frame range, samples, output
     dir) as argv,
   - writes a checkpoint file (params, started_at, last completed
     frame, progress %, last preview path) atomically on every
     frame completion,
   - saves a downscaled preview PNG per frame (or every N% for a
     single-frame render via tile/file output where feasible),
   - prints progress lines in a stable parseable format
     (`JOBPROGRESS <pct> <stage> <detail>`) that the supervising
     client greps from the stream/tail.
   The supervisor loop is client behavior, documented in the
   driver header: stream -> on preview, file_read it and inspect
   -> on bad checkpoint, proc_kill + relaunch with fixed params.

## Rails
- proc_tail / proc_write ride Capability::Exec (same as proc_start
  today); tiers/approvals/audit unchanged in shape. Audit for
  proc_write logs byte count only, never content.
- Add proc_tail + proc_write to is_request() in both relays (Rust
  + cloud-relay TS).
- CLI: `muse-link proc tail <id> [lines]`, `muse-link proc write
  <id> <text>`, proc list output shows the new metadata.

## Success criteria (evidence required)
- J1: Suite: start a proc that prints numbered lines and sleeps;
  tail mid-run returns lines so far + running status; kill it;
  tail after exit returns the retained tail + exit state. PASS/FAIL
  counts reported.
- J2: Suite: client A starts a proc; client A disconnects; proc
  finishes; client B (same link) recovers outcome + tail via
  proc_list/proc_tail. (Two-client recovery is the point of the
  retention design.)
- J3: proc_write round trip: start a proc that echoes stdin
  (e.g. a small shell loop or `cat`), write a line, tail shows it
  echoed. Audit line for the write shows byte count, no content.
- J4: Ring buffer discipline: a proc emitting >2000 lines retains
  exactly the newest 2000 (first retained line number proves the
  drop-oldest boundary); memory-bounded, no growth past the cap.
- J5: Existing suites unregressed (Phase 3 suite + CF suite +
  input suite if landed); Windows CI green; offline workspace
  build exit 0.
- J6 (on-PC, deferred like I5): Blender acceptance — a real render
  via the driver through the link: progress lines stream, at
  least one preview PNG pulled and inspected mid-render, one
  deliberate mid-render kill + relaunch with changed params,
  final frame verified. Parent runs it when the PC is reachable
  and the build is installed.

## Out of scope
- Job scheduling/queues on the device; cron-like behavior.
- Percent parsing inside the protocol (progress semantics live in
  the driver's JOBPROGRESS lines, not in link-core).
- GPU/render farm management; multi-PC jobs.

## Execution limits
- DISPATCH ORDER: after the gui-input branch merges (both touch
  protocol.rs / device.rs / cli / relay request lists; sequential
  avoids rebase churn). Base this branch on the master that
  contains gui-input.
- Branch `agent/<date>-long-jobs`, fresh worktree, lock file,
  heartbeat <=15 min, terminal awaiting-merge / failed only,
  coordinator never merges, `git add` explicit paths only.
- Evidence: JOBS_EVIDENCE.md at branch repo root, per-criterion
  PASS/FAIL with excerpts and counts; J6 marked DEFERRED.
