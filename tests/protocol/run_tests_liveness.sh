#!/usr/bin/env bash
# run_tests_liveness.sh - Muse PC link liveness suite (4 checks).
#
# Regression for the 2026-11-21 incident: the device app stayed
# alive with a TCP socket reading Established while its relay
# connection was half-open (path silently dead) for ~3 hours; the
# old read loop had no ping and no deadline, so it never noticed
# and never reconnected.
#
# Shape: relay <- freeze_proxy <- device. The client talks to the
# relay directly (in the incident the relay and clients were
# healthy; only the device's path died). Once the baseline is
# proven, the proxy blackholes the device's first connection:
# sockets stay open, no FIN/RST, bytes stop moving. The device
# runs with MUSE_PING_INTERVAL_S=2 / MUSE_READ_DEADLINE_S=6, so
# the liveness deadline must fire, the session must be torn down
# with a "liveness" link_error in the audit log, and the device
# must re-register through a fresh proxy connection within the
# poll bound. A signed exec must round-trip after recovery.
#
# Contract: BIN env var = directory holding relay/agent/muse-link.
# Prints one PASS:/FAIL: line per check and a final SUMMARY line;
# exit code = FAIL count.
BIN="${BIN:?set BIN to the directory containing relay, agent and muse-link binaries}"
LINK="${MUSE_LINK_ID:-dev-link}"
# Relay token: the relay refuses to start and the agent/CLI refuse
# to run without an explicitly configured token (no default), so
# the suite sets a throwaway one for its local stack.
export MUSE_LINK_TOKEN="${MUSE_LINK_TOKEN:-local-suite-token}"
SUITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-liveness.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9410}
RPORT=$PORT
PPORT=$((PORT+1))

DIR="$SROOT/run"; mkdir -p "$DIR/data"
printf '%s' '{"map":{"exec":"allow","file_read":"allow","file_write":"allow","gui":"allow"}}' > "$DIR/data/tiers.json"

cleanup() {
  [ -f "$DIR/agent.pid" ] && kill "$(cat "$DIR/agent.pid")" 2>/dev/null
  [ -f "$DIR/proxy.pid" ] && kill "$(cat "$DIR/proxy.pid")" 2>/dev/null
  [ -f "$DIR/relay.pid" ] && kill "$(cat "$DIR/relay.pid")" 2>/dev/null
}
trap cleanup EXIT

RELAY_TOKEN="$MUSE_LINK_TOKEN" RELAY_ADDR="127.0.0.1:$RPORT" RELAY_STATE="$DIR/relay-state.json" \
  "$BIN/relay" > "$DIR/relay.log" 2>&1 &
echo $! > "$DIR/relay.pid"

python3 "$SUITE_DIR/freeze_proxy.py" "$PPORT" "$RPORT" "$DIR/freeze" \
  > "$DIR/proxy.log" 2>&1 &
echo $! > "$DIR/proxy.pid"

env MUSE_RELAY_URL="ws://127.0.0.1:$PPORT" MUSE_LINK_ID="$LINK" \
  MUSE_AGENT_DATA="$DIR/data" \
  MUSE_PING_INTERVAL_S=2 MUSE_READ_DEADLINE_S=6 \
  "$BIN/agent" > "$DIR/agent.log" 2>&1 &
echo $! > "$DIR/agent.pid"

# Wait for the device's first Connected event.
for i in $(seq 1 50); do
  grep -q "Connected" "$DIR/agent.log" 2>/dev/null && break
  sleep 0.2
done

export MUSE_RELAY_URL="ws://127.0.0.1:$RPORT" MUSE_LINK_ID="$LINK"
export MUSE_CLIENT_KEY="$DIR/client.key"
CODE=""
for i in $(seq 1 25); do
  CODE=$(sed -n 's/.*"code": *"\([0-9]*\)".*/\1/p' "$DIR/data/pairing.json" 2>/dev/null)
  [ -n "$CODE" ] && break
  sleep 0.2
done

MARKER="LIVENESS_BASE_$RANDOM"
OUT=$(MUSE_PAIRING_CODE="$CODE" timeout 20 "$BIN/muse-link" exec "echo $MARKER" 2>&1)
if echo "$OUT" | grep -q "$MARKER"; then
  ok "L1 baseline: paired device exec round-trips before the freeze"
else
  bad "L1 baseline: paired device exec round-trips before the freeze (got: $OUT)"
fi

# Blackhole the device's connection: no FIN, no RST, bytes stop.
date +%s.%N > "$DIR/freeze.at"
touch "$DIR/freeze"

# The deadline (6s) + reconnect backoff (2s) + connect should land
# a second Connected well inside 40s. Record the actual elapsed.
RECONNECTED=""
for i in $(seq 1 200); do
  N=$(grep -c "Connected" "$DIR/agent.log" 2>/dev/null || true)
  if [ "${N:-0}" -ge 2 ]; then RECONNECTED=1; break; fi
  sleep 0.2
done
ELAPSED=$(python3 -c "
import time
start = float(open('$DIR/freeze.at').read().strip())
print(f'{time.time() - start:.1f}')")
if [ -n "$RECONNECTED" ]; then
  ok "L2 device re-registers after the blackhole (elapsed ${ELAPSED}s)"
else
  bad "L2 device re-registers after the blackhole (no 2nd Connected in 40s)"
fi

if grep -q '"link_error"' "$DIR/data/audit.jsonl" 2>/dev/null && \
   grep '"link_error"' "$DIR/data/audit.jsonl" | grep -q "liveness"; then
  ok "L3 audit shows the liveness deadline fired (link_error, not a lucky FIN)"
else
  bad "L3 audit shows the liveness deadline fired"
fi

MARKER2="LIVENESS_AFTER_$RANDOM"
OUT2=$(timeout 20 "$BIN/muse-link" exec "echo $MARKER2" 2>&1)
if echo "$OUT2" | grep -q "$MARKER2"; then
  ok "L4 post-recovery: signed exec round-trips on the new connection"
else
  bad "L4 post-recovery: signed exec round-trips on the new connection (got: $OUT2)"
fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit $FAILN
