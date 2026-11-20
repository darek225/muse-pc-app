#!/usr/bin/env bash
# run_tests_cf.sh — wrapper over the Cloudflare relay's in-repo
# suite (cloud-relay/tests/run.mjs, run via `npm test` there).
# That suite spawns a local `wrangler dev` instance of the Worker
# + PairRoom Durable Object and covers token rejection, device
# TOFU, pairing, queueing, restart persistence, and the
# pairing-code persistence regression tests (19 checks).
#
# This wrapper cds to cloud-relay/ relative to THIS script (never
# the caller's cwd), installs node_modules if missing, echoes the
# suite's per-test PASS/FAIL lines, and translates its final
# `PASS=<n> FAIL=<n>` line into the common suite contract.
# Exit code = FAIL count.
set -u
SUITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SUITE_DIR/../.." && pwd)"
CF_DIR="$REPO_ROOT/cloud-relay"
cd "$CF_DIR" || { echo "FAIL: cf-dir-missing"; echo "================ SUMMARY: PASS=0 FAIL=1 ================"; exit 1; }
if [ ! -d node_modules ]; then
  echo "node_modules missing; running npm install"
  npm install > /tmp/muse-cf-npm-install.log 2>&1 || {
    echo "FAIL: cf-npm-install"
    echo "================ SUMMARY: PASS=0 FAIL=1 ================"
    exit 1
  }
fi
OUT="$(mktemp "${TMPDIR:-/tmp}/muse-cf-out.XXXXXX")"
npm test 2>&1 | tee "$OUT"
line=$(grep -E '^PASS=[0-9]+ FAIL=[0-9]+' "$OUT" | tail -1)
if [ -z "$line" ]; then
  echo "FAIL: cf-suite-produced-no-summary"
  echo "================ SUMMARY: PASS=0 FAIL=1 ================"
  exit 1
fi
p=$(echo "$line" | sed -E 's/.*PASS=([0-9]+).*/\1/')
f=$(echo "$line" | sed -E 's/.*FAIL=([0-9]+).*/\1/')
echo "================ SUMMARY: PASS=$p FAIL=$f ================"
exit "$f"
