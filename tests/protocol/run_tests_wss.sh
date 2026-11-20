#!/usr/bin/env bash
# run_tests_wss.sh — W1: live pair + signed exec against a
# production wss relay (SPEC: the Cloudflare relay at
# wss://muse-pc-relay.darekanderson.workers.dev).
#
# Env-gated: runs only when MUSE_RELAY_URL is set and starts with
# wss://. The special value MUSE_RELAY_URL=wss selects the
# production relay URL above. Otherwise the suite prints five
# SKIP lines, a SKIPPED note, a zero SUMMARY, and exits 0.
#
# Contract: BIN env var = directory holding agent/muse-link (no
# local relay is started). Prints one PASS:/FAIL:/SKIP: line per
# check and a final SUMMARY line; exit code = FAIL count.
BIN="${BIN:?set BIN to the directory containing agent and muse-link binaries}"
RELAY_URL="${MUSE_RELAY_URL:-}"
if [ "$RELAY_URL" = "wss" ]; then
  RELAY_URL="wss://muse-pc-relay.darekanderson.workers.dev"
fi
CHECKS="pairing-json agent-wss-connected wss-state wss-exec no-cryptoprovider-panic"
if [ -z "$RELAY_URL" ] || [ "${RELAY_URL#wss://}" = "$RELAY_URL" ]; then
  for c in $CHECKS; do
    echo "SKIP: $c (MUSE_RELAY_URL unset or not a wss:// URL)"
  done
  echo "SKIPPED: wss suite not run (set MUSE_RELAY_URL=wss://... or MUSE_RELAY_URL=wss for production)"
  echo "================ SUMMARY: PASS=0 FAIL=0 ================"
  exit 0
fi

PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-wss.XXXXXX")"
SUFFIX="$(head -c 6 /dev/urandom | od -An -tx1 | tr -d ' \n')"
LINK="wss-test-$SUFFIX"
MARKER="WSS_OK_$SUFFIX"
mkdir -p "$SROOT/data"
printf '%s' '{"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"allow"}}' \
  > "$SROOT/data/tiers.json"
cleanup() { [ -f "$SROOT/agent.pid" ] && kill "$(cat "$SROOT/agent.pid")" 2>/dev/null; }
trap cleanup EXIT

echo "----- WSS setup link_id=$LINK relay=$RELAY_URL marker=$MARKER -----"
env MUSE_RELAY_URL="$RELAY_URL" MUSE_LINK_ID="$LINK" \
  MUSE_AGENT_DATA="$SROOT/data" \
  "$BIN/agent" > "$SROOT/agent.log" 2>&1 &
echo $! > "$SROOT/agent.pid"
echo "agent pid: $(cat "$SROOT/agent.pid")"

# pairing-json: the agent wrote pairing.json with a 6-char code
# for our throwaway link_id.
pj=""
for i in $(seq 1 20); do
  [ -f "$SROOT/data/pairing.json" ] && { pj=1; break; }
  sleep 0.5
done
code=""
if [ -n "$pj" ]; then
  code=$(python3 -c "import json; print(json.load(open('$SROOT/data/pairing.json'))['code'])" 2>/dev/null)
  lid=$(python3 -c "import json; print(json.load(open('$SROOT/data/pairing.json'))['link_id'])" 2>/dev/null)
  cat "$SROOT/data/pairing.json"; echo
fi
if [ -n "$code" ] && [ "${#code}" = 6 ] && [ "$lid" = "$LINK" ]; then
  ok pairing-json; else bad pairing-json; fi
echo "pairing code read: len=${#code}"

# agent-wss-connected: the agent's log reaches the Connected
# event. Allow up to 90s: a first wss connect from a cold egress
# tunnel once took ~30s (see WSS_EVIDENCE.md).
conn=0
for i in $(seq 1 180); do
  grep -q "Connected" "$SROOT/agent.log" 2>/dev/null && { conn=1; break; }
  sleep 0.5
done
cat "$SROOT/agent.log"
if [ "$conn" = 1 ]; then ok agent-wss-connected; else bad agent-wss-connected; fi

# wss-state: pair via the real CLI over wss.
out=$(env MUSE_RELAY_URL="$RELAY_URL" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$SROOT/client.key" MUSE_PAIRING_CODE="$code" \
  timeout 30 "$BIN/muse-link" state 2>&1); ec=$?
echo "state exit: $ec out: $out"
if [ "$ec" = 0 ] && echo "$out" | grep -q "paused=false"; then ok wss-state; else bad wss-state; fi

# wss-exec: signed exec returns the marker.
out=$(env MUSE_RELAY_URL="$RELAY_URL" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$SROOT/client.key" \
  timeout 30 "$BIN/muse-link" exec echo "$MARKER" 2>&1); ec=$?
echo "exec exit: $ec out: $out"
if [ "$ec" = 0 ] && echo "$out" | grep -q "$MARKER"; then ok wss-exec; else bad wss-exec; fi

# no-cryptoprovider-panic: neither log mentions CryptoProvider
# or a panic (the rustls provider regression this suite guards).
panicflag=0
grep -q "CryptoProvider" "$SROOT/agent.log" && panicflag=1
grep -qi "panic" "$SROOT/agent.log" && panicflag=1
echo "panic flag: $panicflag"
if [ "$panicflag" = 0 ]; then ok no-cryptoprovider-panic; else bad no-cryptoprovider-panic; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
