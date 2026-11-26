# SPEC: proc_kill must promptly terminate the whole process tree (2026-11-20)

## Defect, observed live 2026-11-20 (J6 kill beat)

A supervised render job (cmd /c -> python driver -> blender.exe per
frame) was issued `proc_kill` mid-run. The device acked `ok=true`
immediately, but:

- the job kept producing output for ~38 more seconds,
- it completed ALL remaining work (final frame rendered, checkpoint
  advanced to 100%),
- only then did the proc exit, with exit_code=1,
- after which no blender/python processes remained.

So the termination eventually took effect, but not promptly, and the
ack reported success long before the tree was dead. A supervisor
killing a runaway or wrong job would keep burning CPU/GPU for as long
as the current frame's work takes to finish. On a genuinely long
frame (minutes to hours) that is a failed kill.

## Fix requirements

1. `proc_kill` terminates the ENTIRE process tree rooted at the
   spawned proc, promptly (seconds, not task-completion time). The
   robust Windows mechanism is a Job Object: assign every spawned
   proc to a job at start, terminate the job on kill
   (TerminateJobObject), so grandchildren cannot escape or linger.
   An equivalent mechanism is acceptable if the tests below prove
   the same behavior.
2. The kill response must not report success until the tree is
   actually dead (verified: root process exited AND no descendant
   remains), or a short bounded deadline passes, in which case it
   returns a distinct failure rather than ok=true.
3. proc state must reflect reality throughout: after a successful
   kill the proc shows as exited (killed) promptly in proc_list,
   with last_output_at frozen at the last real output.
4. Normal completion is unaffected: exit codes, ring buffer tail,
   proc_write, and checkpoint behavior from SPEC_LONG_JOBS stay
   exactly as they are. A proc that finishes on its own before the
   kill lands reports its real exit code, not a kill.

## Success criteria

1. New regression test in the jobs suite: spawn a nested job shaped
   like the real one (a shell running a python that spawns a
   long-sleeping grandchild process that writes periodic output).
   Issue proc_kill. Assert within 10 seconds: kill reports success,
   proc_list shows the proc exited, and NO process from the tree
   (root, child, grandchild) remains alive on the test machine
   (checked by pid).
2. The same test asserts the grandchild produced no output after
   the kill timestamp (tail is frozen).
3. Existing suites stay green: jobs PASS=4 (plus the new test),
   Phase 3 PASS=30, input PASS=13, windows PASS=6, W1 PASS=5,
   CF PASS=19, link-core unit tests pass.
4. Windows CI SUCCESS on the branch tip.
5. Evidence file maps every criterion to gate output and states the
   kill mechanism at file/line level, including what the old code
   did (why the tree survived ~38s).
