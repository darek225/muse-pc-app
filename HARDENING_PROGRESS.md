# Muse PC hardening pass — progress log (2026-11-30)

Branch: agent/musepc-hardening off origin/master @ 350c933.
Spec: TASK_SPEC_20261130_hardening.md.

| Item | Status | Evidence |
|---|---|---|
| A1 baseline audit | DONE | Base tree @ 350c933, binaries built from desktop-excluded scratch copy of app/. Exact counts: link-core unit tests 25 passed / 0 failed; phase3 PASS=30 FAIL=0; input PASS=13 FAIL=0; jobs PASS=5 FAIL=0; jobs_stress PASS=1 FAIL=0; windows PASS=6 FAIL=0; api pass=13 fail=0; liveness PASS=4 FAIL=0; cf PASS=21 FAIL=0. WSS suite not run against the production relay (spec constraint: no live actions / no deployed-relay changes tonight); it is env-gated and skips cleanly without MUSE_RELAY_URL. |
| A1 FOUND list | DONE | FOUND-1: queued GUI input executes stale on reconnect; a TTL staleness guard is an explicit follow-up slice (INPUT_EVIDENCE.md:119-129; related design entry DESIGN.md:224 queued-task TTL/preconditions). FOUND-2: J6 on-PC Blender acceptance DEFERRED, parent runs on-PC (SPEC_LONG_JOBS.md:77; JOBS_EVIDENCE.md:36). FOUND-3: full E2E encryption is a deferred roadmap item, ships first if the relay becomes third-party infrastructure (DESIGN.md:155). FOUND-4 (in-scope origin of B2): API_EVIDENCE.md:143, the 30s first-frame window is tight for the full lane. No TODO/FIXME/XXX markers exist in app/crates (grep, 2026-11-30). |
