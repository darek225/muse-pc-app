#!/usr/bin/env bash
# run_tests_api.sh - Muse PC local agent-API suite (SPEC_API.md).
#
# Shape: relay <- agent (device, hosts the API endpoint on
# 127.0.0.1) and two kinds of API clients: api_client.js talking
# to the local endpoint, and the shipped `muse-link api-listen`
# driven over a FIFO as the scripted agent subscriber. The agent
# runs with MUSE_API_AGENT_TIMEOUT_S=3 so the no-subscriber path
# resolves fast. B2: MUSE_API_AGENT_TIMEOUT_FULL_S=8 gives the
# full lane a longer first-frame window; A12/A13 cover it.
#
# Checks: A1 bind is 127.0.0.1 only; A2 wrong token rejected, no
# ready; A3 auth ok, ready reports agent_subscribed=false; A4
# batch of 3 waits streams 3 step frames in order + done; A5
# batch with a non-preauthorized step is rejected whole (step
# index + kind named, zero execution); A6 prompt with no
# subscriber -> no_agent_subscribed; A7 (after api-listen
# subscribes) ready reports agent_subscribed=true; A8 streamed
# answer reassembles exactly, first chunk before last; A9
# escalation round trip (escalated notice, same task id, done
# escalated=true); A10 depth rows: lane fast->fast, full->full,
# auto->fast (asserted on the ApiTask the subscriber received);
# A11 audit hygiene: prompt text and the api_token never appear
# in audit.jsonl.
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
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-api.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9510}
RPORT=$PORT
APORT=$((PORT+1))

DIR="$SROOT/run"; mkdir -p "$DIR/data"
printf '%s' '{"map":{"exec":"allow","file_read":"allow","file_write":"allow","gui":"allow"}}' > "$DIR/data/tiers.json"

cleanup() {
  exec 7>&- 2>/dev/null
  [ -f "$DIR/listen.pid" ] && kill "$(cat "$DIR/listen.pid")" 2>/dev/null
  [ -f "$DIR/agent.pid" ] && kill "$(cat "$DIR/agent.pid")" 2>/dev/null
  [ -f "$DIR/relay.pid" ] && kill "$(cat "$DIR/relay.pid")" 2>/dev/null
}
trap cleanup EXIT

wait_line() { # file pattern [tenths]
  local n="${3:-75}"
  for _ in $(seq 1 "$n"); do
    grep -q "$2" "$1" 2>/dev/null && return 0
    sleep 0.2
  done
  return 1
}

RELAY_TOKEN="$MUSE_LINK_TOKEN" RELAY_ADDR="127.0.0.1:$RPORT" RELAY_STATE="$DIR/relay-state.json" \
  "$BIN/relay" > "$DIR/relay.log" 2>&1 &
echo $! > "$DIR/relay.pid"

env MUSE_RELAY_URL="ws://127.0.0.1:$RPORT" MUSE_LINK_ID="$LINK" \
  MUSE_AGENT_DATA="$DIR/data" \
  MUSE_API_PORT="$APORT" MUSE_API_AGENT_TIMEOUT_S=3 \
  MUSE_API_AGENT_TIMEOUT_FULL_S=8 \
  "$BIN/agent" > "$DIR/agent.log" 2>&1 &
echo $! > "$DIR/agent.pid"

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
MARKER="API_BASE_$RANDOM"
OUT=$(MUSE_PAIRING_CODE="$CODE" timeout 20 "$BIN/muse-link" exec "echo $MARKER" 2>&1)
if ! echo "$OUT" | grep -q "$MARKER"; then
  bad "A0 baseline: paired device exec round-trips (got: $OUT)"
  echo "SUMMARY pass=$PASSN fail=$FAILN"
  exit "$FAILN"
fi

# The endpoint creates api_token + api.json in the data dir.
for i in $(seq 1 25); do
  [ -s "$DIR/data/api_token" ] && break
  sleep 0.2
done
TOKEN_FILE="$DIR/data/api_token"

client() { node "$SUITE_DIR/api_client.js" --port "$APORT" --token-file "$TOKEN_FILE" "$@"; }

# A1: the API socket is bound to 127.0.0.1 only.
if ss -ltn 2>/dev/null | grep -q "127.0.0.1:$APORT" \
   && ! ss -ltn 2>/dev/null | grep -Eq "(0\.0\.0\.0|\*|\[::\]):$APORT"; then
  ok "A1 endpoint binds 127.0.0.1 only (port $APORT)"
else
  bad "A1 endpoint binds 127.0.0.1 only (port $APORT)"
fi

# A2: wrong token -> unauthorized, no ready.
if client --scenario auth-bad > "$DIR/a2.out" 2>&1 && grep -q "RESULT auth-bad ok" "$DIR/a2.out"; then
  ok "A2 wrong token is rejected without a ready frame"
else
  bad "A2 wrong token is rejected without a ready frame (see $DIR/a2.out)"
fi

# A3: auth ok; no subscriber yet.
if client --scenario auth-ok --expect-subscribed false > "$DIR/a3.out" 2>&1 && grep -q "RESULT auth-ok ok" "$DIR/a3.out"; then
  ok "A3 auth ok; ready reports agent_subscribed=false before any subscriber"
else
  bad "A3 auth ok; ready reports agent_subscribed=false (see $DIR/a3.out)"
fi

# A4: batch of 3 waits.
if client --scenario batch-ok --id batch1 > "$DIR/a4.out" 2>&1 && grep -q "RESULT batch-ok ok" "$DIR/a4.out"; then
  ok "A4 batch of 3 wait steps streams 3 step results in order + done"
else
  bad "A4 batch of 3 wait steps streams 3 step results in order + done (see $DIR/a4.out)"
fi

# A5: whole-batch rejection.
if client --scenario batch-reject --id batch2 > "$DIR/a5.out" 2>&1 && grep -q "RESULT batch-reject ok" "$DIR/a5.out"; then
  ok "A5 batch with a key step is rejected whole (step 1, kind key), zero steps execute"
else
  bad "A5 batch with a key step is rejected whole (see $DIR/a5.out)"
fi

# A6: prompt with no subscriber -> no_agent_subscribed.
if client --scenario prompt-nosub --id nosub1 --prompt "SUITEPROMPTMARKER nobody is listening" --timeout 15000 > "$DIR/a6.out" 2>&1 && grep -q "RESULT prompt-nosub ok" "$DIR/a6.out"; then
  ok "A6 prompt with no subscriber returns no_agent_subscribed"
else
  bad "A6 prompt with no subscriber returns no_agent_subscribed (see $DIR/a6.out)"
fi

# Bring up the shipped subscriber, driven over a FIFO.
mkfifo "$DIR/api.fifo"
exec 7<>"$DIR/api.fifo"
"$BIN/muse-link" api-listen < "$DIR/api.fifo" > "$DIR/listen.out" 2> "$DIR/listen.err" &
echo $! > "$DIR/listen.pid"
if ! wait_line "$DIR/listen.err" "subscribed as agent" 50; then
  bad "A7 muse-link api-listen subscribes (see $DIR/listen.err)"
  echo "SUMMARY pass=$PASSN fail=$FAILN"
  exit "$FAILN"
fi
sleep 0.5

# A7: ready now reports the live subscription.
if client --scenario auth-ok --expect-subscribed true > "$DIR/a7.out" 2>&1 && grep -q "RESULT auth-ok ok" "$DIR/a7.out"; then
  ok "A7 ready reports agent_subscribed=true once api-listen is subscribed"
else
  bad "A7 ready reports agent_subscribed=true once api-listen is subscribed (see $DIR/a7.out)"
fi

# A8: streamed answer via the FIFO-driven subscriber.
client --scenario prompt --id stream1 \
  --prompt "SUITEPROMPTMARKER stream test" \
  --expect "Hello, streamed world" --escalated false --timeout 30000 \
  > "$DIR/a8.out" 2>&1 &
CPID=$!
if wait_line "$DIR/listen.out" "current stream1" 75; then
  printf 'Hello, \n' >&7; sleep 0.25
  printf 'streamed \n' >&7; sleep 0.25
  printf 'world\n' >&7
  printf '.\n' >&7
fi
wait $CPID
if grep -q "RESULT prompt ok" "$DIR/a8.out"; then
  ok "A8 agent answer streams in chunks and reassembles exactly (first chunk before last)"
else
  bad "A8 agent answer streams in chunks and reassembles exactly (see $DIR/a8.out)"
fi

# A9: escalation round trip.
client --scenario prompt --id esc1 \
  --prompt "SUITEPROMPTMARKER escalation test" \
  --expect "part one part two" --escalated true --timeout 30000 \
  > "$DIR/a9.out" 2>&1 &
CPID=$!
if wait_line "$DIR/listen.out" "current esc1" 75; then
  printf 'part one \n' >&7; sleep 0.25
  printf '/escalate\n' >&7; sleep 0.25
  printf 'part two\n' >&7
  printf '.\n' >&7
fi
wait $CPID
if grep -q "RESULT prompt ok" "$DIR/a9.out"; then
  ok "A9 depth=fast task escalates mid-answer: escalated notice + same-id completion"
else
  bad "A9 depth=fast task escalates mid-answer (see $DIR/a9.out)"
fi

# A10: depth rows asserted on the ApiTask the subscriber received.
depth_of() { grep "\"id\":\"$1\"" "$DIR/listen.out" | tail -1 | sed -n 's/.*"depth":"\([^"]*\)".*/\1/p'; }
depth_row() { # lane-arg id want-depth label
  local lane_arg="$1" id="$2" want="$3" label="$4"
  local extra=()
  [ -n "$lane_arg" ] && extra=(--lane "$lane_arg")
  client --scenario prompt --id "$id" --prompt "SUITEPROMPTMARKER depth $id" \
    --expect "ok" --escalated false --timeout 30000 "${extra[@]}" \
    > "$DIR/a10-$id.out" 2>&1 &
  local cpid=$!
  if wait_line "$DIR/listen.out" "current $id" 75; then
    printf 'ok\n' >&7
    printf '.\n' >&7
  fi
  wait $cpid
  local got
  got=$(depth_of "$id")
  if grep -q "RESULT prompt ok" "$DIR/a10-$id.out" && [ "$got" = "$want" ]; then
    ok "A10 router depth: $label -> ApiTask depth $want"
  else
    bad "A10 router depth: $label -> ApiTask depth $want (got depth=$got; see $DIR/a10-$id.out)"
  fi
}
depth_row fast depthfast fast "lane=fast"
depth_row full depthfull full "lane=full"
depth_row "" depthauto fast "lane omitted (auto)"

# A12 (B2): a full-lane task whose first chunk arrives after the
# 3 s fast window (here: 5 s) still completes, because depth=full
# uses the longer full-lane first-frame window (8 s in this suite).
client --scenario prompt --id slowfull \
  --prompt "SUITEPROMPTMARKER slow full lane" --lane full \
  --expect "slow answer" --escalated false --timeout 30000 \
  > "$DIR/a12.out" 2>&1 &
CPID=$!
if wait_line "$DIR/listen.out" "current slowfull" 75; then
  sleep 5
  printf 'slow answer\n' >&7
  printf '.\n' >&7
fi
wait $CPID
if grep -q "RESULT prompt ok" "$DIR/a12.out"; then
  ok "A12 full-lane first frame at 5s (past the 3s fast window) completes"
else
  bad "A12 full-lane first frame at 5s (past the 3s fast window) completes (see $DIR/a12.out)"
fi

# A13 (B2): a full-lane task whose subscriber never answers still
# times out with no_agent_subscribed (the window is longer, not
# infinite). The subscriber stays connected but silent.
if client --scenario prompt-nosub --id deadfull --lane full --prompt "SUITEPROMPTMARKER dead full lane" --timeout 25000 > "$DIR/a13.out" 2>&1 && grep -q "RESULT prompt-nosub ok" "$DIR/a13.out"; then
  ok "A13 silent full-lane task still times out with no_agent_subscribed"
else
  bad "A13 silent full-lane task still times out with no_agent_subscribed (see $DIR/a13.out)"
fi

# A11: audit hygiene.
AUDIT="$DIR/data/audit.jsonl"
TOKEN=$(cat "$TOKEN_FILE")
if [ -f "$AUDIT" ] \
   && grep -q "api_submit" "$AUDIT" \
   && ! grep -qF "SUITEPROMPTMARKER" "$AUDIT" \
   && ! grep -qF "$TOKEN" "$AUDIT"; then
  ok "A11 audit records endpoint events but never prompt text or the api_token"
else
  bad "A11 audit records endpoint events but never prompt text or the api_token"
fi

echo "SUMMARY pass=$PASSN fail=$FAILN"
exit "$FAILN"
