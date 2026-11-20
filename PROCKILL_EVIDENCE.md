# proc_kill Tree-Termination Evidence (SPEC_PROCKILL)

Branch: `agent/20261120-prockill` off master `6a4db74`
Fix commits: `2fbf3f8` (the fix: app/crates/link-core/src/
procs.rs, app/crates/link-core/Cargo.toml, app/Cargo.lock),
`7aa7bd5` and `322e8aa` (Windows CI compile fixes, below).
Final tip verified by CI: `322e8aa`.
Worker: prockill slice, 2026-11-20. Coordinator re-runs gates
independently; all outputs below are first-run unless noted.

## What the old code did, and why the tree survived ~38s

- `ProcRegistry::start` spawned `cmd /C <cmd>` (Windows) or
  `sh -c <cmd>` (Unix) with `kill_on_drop(false)` and no tree
  container: no Job Object, no process group. The tree was
  untracked.
- The waiter answered a kill with `child.kill().await`, which
  terminates ONLY the root process (the shell). Descendants
  (cmd -> python -> blender) kept running and kept the
  stdout/stderr pipes open.
- Because of the EOF-gating invariant, the proc could not be
  marked exited until both pipe readers hit EOF, which could
  only happen when the surviving tree finished on its own. In
  the 2026-11-20 live repro the job ran ~38 more seconds,
  completed ALL remaining work, then exited with code 1.
- `ProcRegistry::kill` fired a oneshot and returned `true`
  immediately, so the `ProcKilled` ack (`device.rs`
  `proc_kill_task`, unchanged) reported `ok=true` before
  anything had died.

## The fix, at file/line level (procs.rs unless noted)

Tree container (`TreeControl`, procs.rs:122-190), created at
spawn and stored immutably in `ProcSlot.tree`:

- Windows (`create_job_for_child`, procs.rs:197-227): right
  after spawn, `CreateJobObjectW`, `SetInformationJobObject`
  with `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` whose
  `BasicLimitInformation.LimitFlags =
  JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (line 208), then
  `AssignProcessToJobObject` with the child's raw handle
  (line 220). The raw job handle value is stored in the slot
  for the proc's lifetime and never closed early (closing the
  last handle would itself kill the job). If any step fails,
  the proc degrades to the old root-only kill rather than
  failing to start. Cargo.toml: `Win32_System_JobObjects`
  added to the existing target-gated `windows` 0.58 dep.
- Unix (procs.rs:318, 331-335): `builder.process_group(0)`
  before spawn, so the child leads its own process group
  (pgid == child pid, recorded in the slot). Cargo.toml:
  `libc = "0.2"` added as a `cfg(unix)` target dep (already in
  Cargo.lock at 0.2.191 as a transitive dep; the lock change
  is the single `"libc"` line in link-core's entry).

Termination (`TreeControl::terminate`, procs.rs:148-169):
Windows calls `TerminateJobObject(job, 1)` (line 155); Unix
calls `libc::killpg(pgid, SIGKILL)` (line 165). The waiter's
kill branch (line 380) and timeout branch (line 387) both call
`slot_w.tree.terminate()` first, then `child.kill().await` as
root fallback; the timeout branch keeps `timed_out=true`.
A descendant that setsids itself out of the group is out of
scope, per the brief.

Verified ack (`ProcRegistry::kill`, procs.rs:499-530): after
firing the kill oneshot, it polls every 20ms until (a) the
waiter's done flag is set - which the EOF gate makes imply
every pipe-holding descendant is dead - and (b) on Unix
`TreeControl::group_gone` (procs.rs:177-190) confirms
`killpg(pgid, 0)` fails with ESRCH. Deadline is
`KILL_VERIFY_DEADLINE` = 5s (procs.rs:114, documented at the
constant); if it passes with the tree still alive, `kill`
returns `false`. `device.rs` is unchanged: `ProcKilled.ok`
was already a bool, no wire change.

Already-exited procs: `kill` still returns `false` when the
done flag is set at entry, and nothing overwrites the real
exit code (regression-tested, below).

## Success criteria -> gate output

### 1. New regression test: nested tree killed, no pid alive within 10s

Jobs suite `run_tests_jobs.sh` (in
~/workspace/.tmp-build/phase3-assets, the harness location for
all suites) gained test J5: `proc-start` runs
`python3 -c "...Popen(['sh','-c','while true; do echo
J5TICK<run-unique>; sleep 0.5; done']); time.sleep(120)"`,
i.e. root sh -> python -> grandchild sh loop, exactly the
J6 shape. The test waits for >=2 ticks in proc tail, records
every tree pid via `pgrep -f <marker>` (excluding the
muse-link client/timeout wrapper, whose argv also carries
the command string), issues `proc kill`, and asserts within
10s of the kill timestamp: ok=true, tail/list show exited,
every recorded pid dead (`/proc/<pid>` absent or state Z),
and the tick count frozen. A trap + explicit cleanup
`pkill -f <marker>` runs even on failure.

First run output (BIN = scratch build of this branch):

```
j5 proc: proc-1795193838205-21364-4 / ticks before kill: 2 / tree pids: 21683 21684 21686
kill: proc_kill proc-1795193838205-21364-4 ok=true / tail header: proc_tail ... status=exited ... last_output_at=1795193839250 / list entry: ... exited ... last_output_at=1795193839250 ...
ticks at kill: 3 / ticks ~2s later: 3 / tree alive after kill: 0
PASS: J5
================ SUMMARY: PASS=5 FAIL=0 ================
```

Tree pids recorded: 21683 (root sh), 21684 (python), 21686
(grandchild sh). All dead at first check after the kill ack.

Unit level (cargo test, same assertions in-process):
`procs::tests::kill_terminates_whole_process_group` PASS -
starts root sh with a background grandchild sh ticking every
0.5s, `kill()` returns true in <5s, status exited, process
group confirmed gone (ESRCH), tick count and last_output_at
unchanged 1.2s later.

### 2. No grandchild output after the kill timestamp

J5 above: ticks at kill = 3, ticks ~2s later = 3, and the
tail header's `last_output_at` is identical in the tail and
the proc list entry (1795193839250, the last real tick before
the kill). Unit test asserts the same freeze
(`tail2.last_output_at == tail.last_output_at`).

### 3. Existing suites stay green

All run against a desktop-excluded scratch build of this
branch (~/workspace/.tmp-build/prockill-copy, rsproxy
`.cargo/config.toml` copied in, TMPDIR on the overlay):

- cargo test -p link-core: `15 passed; 0 failed` (13 prior +
  the 2 new tests:
  `kill_terminates_whole_process_group`,
  `kill_after_natural_exit_returns_false_and_keeps_exit_code` -
  the latter proves requirement 4: kill of a naturally exited
  proc returns false and exit_code stays 7).
- run_tests_jobs.sh: `SUMMARY: PASS=5 FAIL=0` (J1-J4 + J5).
- run_tests_phase3.sh: `SUMMARY: PASS=30 FAIL=0`. The script
  hardcodes BIN to ~/workspace/.tmp-build/race-copy/target/debug;
  race-copy was moved aside to race-copy-prev-prockill and
  replaced with a symlink to the prockill scratch build, as in
  previous slices.
- run_tests_input.sh: `SUMMARY: PASS=13 FAIL=0`.
- run_tests_windows.sh: `SUMMARY: PASS=6 FAIL=0`.
- run_tests_wss.sh: `SUMMARY: PASS=5 FAIL=0`.
- CF suite (worktree cloud-relay, `npm install` then
  `npm test`, wrangler dev harness): `PASS=19 FAIL=0`.

Build note: the very first `cargo test` in the fresh scratch
copy could not run `--offline` because the windows-only
`image` dep chain (adler2 etc.) was not in the local registry
cache; that one run went through the rsproxy mirror (GET) to
populate the cache. Every build/test after that, including
the gated `cargo build --offline`, ran offline clean.

### 4. Windows CI on the branch tip

Workflow `build-windows` (push trigger is master-only, so the
branch was verified by `workflow_dispatch`, as in previous
slices). Three runs, reported honestly:

- Run 44779297397 on `2fbf3f8`: FAILURE, 8 compile errors in
  the compile gate, all in this slice's Windows code path:
  (a) `CreateJobObjectW` unresolved - in windows 0.58 it is
  gated behind the `Win32_Security` feature (its
  SECURITY_ATTRIBUTES parameter); (b) `image` unresolved in
  gui.rs - the Cargo.toml edit had displaced the `image = ...`
  line into the new cfg(unix) table; (c) `Child::as_raw_handle`
  does not exist on tokio's Child. Fixed in `7aa7bd5`
  (Win32_Security feature added, image restored under
  cfg(windows), `raw_handle()`).
- Run 44780932456 on `7aa7bd5`: FAILURE, exactly 1 error:
  E0308 at procs.rs:218, `raw_handle()` returns
  `Option<*mut c_void>`, not `*mut c_void`. Fixed in `322e8aa`
  (`child.raw_handle()?`; create_job_for_child already returns
  Option).
- Run 44783263852 on `322e8aa`: **SUCCESS** (status completed,
  conclusion success), headSha
  `322e8aa3c77695bbe160506fb5b8d1a6cb080866` = branch tip at
  dispatch time. The compile gate, release bundle and NSIS
  installer steps all passed, so the cfg(windows) Job Object
  code compiles and links on a real Windows runner.

A local `cargo check --target x86_64-pc-windows-msvc` was
attempted as a pre-check but cannot complete on this Linux VM:
ring's build script needs MSVC `lib.exe`, which does not exist
here (pre-existing environment limit, unrelated to this
change). CI is the Windows compile gate.

After the final fix commit, the Linux gates were re-run
against the exact tip code (scratch copy re-synced):
cargo test -p link-core `15 passed; 0 failed`, cargo build
--offline clean, jobs suite `PASS=5 FAIL=0` (J5 rerun: tree
pids 3268 3269 3270, ticks at kill 3, ~2s later 3, alive 0).

### 5. This file

Maps criteria 1-5 to the gate outputs above and states the
mechanism at file/line level, including the old behaviour.

## Out of scope, noted only

`exec.rs` shares the root-only pattern (one-shot exec:
`kill_on_drop(true)` at line 61, `child.kill().await` on its
timeout path at line 97). Not touched, per the brief; a
one-shot exec has no long-lived tree contract like procs.

## NOT claimed

- Live Windows Job Object behaviour on Darek's PC is NOT
  proven by this slice. What is proven for Windows: the
  cfg(windows) code compiles on a real Windows runner
  (criterion 4) and follows the documented Job Object pattern
  (create, set KILL_ON_JOB_CLOSE, assign at spawn, terminate
  on kill). Live verification happens after merge + install
  on the PC, owned by the parent.
- The Linux process-group path IS proven live end-to-end by
  J5 and the unit test above.
- A descendant that deliberately setsids into a new group
  (Unix) or breaks away from the job (Windows,
  CREATE_BREAKAWAY_FROM_JOB - not set by this code, and job
  assignment happens before the child can spawn anything)
  is outside the proven envelope.
