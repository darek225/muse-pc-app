# SPEC: commit the protocol test suites + recovery docs into the repo (2026-11-20)

## Why

On 2026-11-20, VM storage cleanups pruned ~/workspace/.tmp-build,
which held the ONLY copies of the Muse PC protocol test suites
(run_tests_phase3/input/jobs/wss/cf/windows + raw.js) and the VM
client key. The suites were never committed anywhere. The gates that
verified every Muse PC slice since Phase 3 existed only on one
machine's scratch disk. Darek's direction: this material belongs in
the repo, recoverable by anyone, so it cannot happen again (to us or
to anyone else who picks up this project).

## Deliverables (all committed on one branch)

1. `tests/protocol/` in darek225/muse-pc-app containing recreated
   suite scripts equivalent to the lost ones:
   - run_tests_phase3.sh (30 checks: link, pairing incl. race,
     approvals, tiers, exec/files, proc basics, UIA, screenshot)
   - run_tests_input.sh (13 checks: uia_action + raw input + batch)
   - run_tests_jobs.sh (5 checks: J1-J4 long-job supervision + J5
     nested-tree kill regression from SPEC_PROCKILL)
   - run_tests_jobs_stress.sh (J4 fast high-volume tail stress)
   - run_tests_windows.sh (6 checks: window_list, background
     snapshot, verified raise)
   - run_tests_wss.sh (W1: live pair + signed exec against the
     production wss relay; must be skippable via env when offline,
     default ON only when MUSE_RELAY_URL points at wss)
   - run_tests_cf.sh (19 checks vs a local `wrangler dev` instance of
     cloud-relay/, incl. the 5 pairing-code persistence/restart tests)
   - raw.js (shared raw-protocol helper the suites use)
   Behavior contract for every script: BIN env var names the dir
   holding agent/relay/muse-link binaries (no hardcoded paths
   anywhere; the lost Phase 3 script's hardcoded BIN was a known
   wart, do not reproduce it), MUSE_LINK_ID=dev-link default,
   prints one PASS/FAIL line per check and a final
   `SUMMARY: PASS=<n> FAIL=<n>` line, exit code = FAIL count.
   Check inventories are reconstructed from the evidence files at
   the repo root (PHASE3_EVIDENCE.md, CF_RELAY_EVIDENCE.md,
   WSS_EVIDENCE.md, WINDOWS_EVIDENCE.md, PROCKILL_EVIDENCE.md,
   RACE_EVIDENCE.md, SIGNING_EVIDENCE.md, JOBS/INPUT evidence) and
   the SPEC_*.md files; where an evidence file names a check, the
   recreated suite must contain an equivalent check.
2. `tests/protocol/README.md`: how to build the binaries, how to run
   each suite, required env, what each suite proves, and the rule
   that gates for future slices run from a clean clone of this repo.
3. `RECOVERY.md` at repo root: operator recovery procedures with NO
   secrets: where device state lives on the PC (app-data dir:
   device.key, pairing.json, tiers.json, audit.jsonl), where the
   client key lives and how to re-pair after losing it (fresh key
   file + current code from the device's pairing.json or console,
   MUSE_PAIRING_CODE on any client command), how to redeploy the
   Cloudflare relay (wrangler, personal account, project path), how
   to rebuild and reinstall the Windows app (CI artifacts), and the
   durable-assets rule: nothing operational lives only in scratch
   dirs; if it would hurt to lose, it gets committed or documented
   here.
4. `.gitignore` entries if needed so built binaries/keys can never
   be committed by accident (client keys, *.key, target dirs inside
   tests/).

## Success criteria

1. From a CLEAN clone of the branch in a fresh directory: build the
   non-desktop workspace, then run phase3, input, jobs, windows
   suites against those binaries: PASS counts 30/13/5/6, FAIL=0.
2. CF suite from the clean clone against local wrangler dev:
   PASS=19 FAIL=0. W1 either passes against production or is
   explicitly skipped by its env gate with the skip visible in
   output (production W1 from the VM was PASS=5 when last run).
3. Unit tests: cargo test -p link-core green (15).
4. No file in the branch contains a secret, key material, or a
   hardcoded /home/hatch or .tmp-build path (grep-verified).
5. Windows CI SUCCESS on the branch tip (the repo must still build;
   tests/ additions must not break the app build).
6. Evidence file SUITES_EVIDENCE.md maps every criterion to output,
   and lists any check from the old suites that could NOT be
   reconstructed from evidence, honestly, rather than inventing
   equivalence.
