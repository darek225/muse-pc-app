#!/usr/bin/env bash
# run_tests_hardening.sh - Muse PC hardening pass suite
# (TASK_SPEC_20261130_hardening.md).
#
# Checks: H1 B1 device reads UTF-16LE/UTF-16BE/UTF-8 files back
# byte-identical as text; H2 B3 CLI argument misuse exits
# non-zero with a usage line and no panic, and `write <path> -`
# takes content from stdin; H3 B4 a wrong-key client is refused
# with a named bad_signature class (fast, exit 1); H4 B4 a
# device-offline state attempt is labelled device_offline and
# the two classes are distinguishable; H5 F1 `muse-link health`
# prints state + recent connection events and the device keeps
# connection-log.jsonl; H6 F1 a relay bounce is recorded in the
# history as disconnected + connected.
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
export MUSE_LINK_ID="$LINK"
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-hardening.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9710}
DIR="$SROOT/H"; mkdir -p "$DIR/data"
printf '%s' '{"map":{"exec":"allow","file_read":"allow","file_write":"allow","gui":"allow"}}' > "$DIR/data/tiers.json"

cleanup() {
  [ -f "$DIR/relay.pid" ] && kill "$(cat "$DIR/relay.pid")" 2>/dev/null
  [ -f "$DIR/agent.pid" ] && kill "$(cat "$DIR/agent.pid")" 2>/dev/null
}
trap cleanup EXIT

start_relay() {
  RELAY_TOKEN="$MUSE_LINK_TOKEN" RELAY_ADDR="127.0.0.1:$PORT" RELAY_STATE="$DIR/relay-state.json" \
    "$BIN/relay" > "$DIR/relay.log" 2>&1 &
  echo $! > "$DIR/relay.pid"
}
start_agent() {
  env MUSE_RELAY_URL="ws://127.0.0.1:$PORT" MUSE_LINK_ID="$LINK" \
    MUSE_AGENT_DATA="$DIR/data" \
    "$BIN/agent" > "$DIR/agent.log" 2>&1 &
  echo $! > "$DIR/agent.pid"
}
wait_connected() { # min Connected count in agent log
  local want=$1 i n
  for i in $(seq 1 60); do
    n=$(grep -c "Connected" "$DIR/agent.log" 2>/dev/null || true)
    [ "${n:-0}" -ge "$want" ] && return 0
    sleep 0.5
  done
  echo "harness: agent never connected ($want)" >&2; return 1
}
run_link() {
  env MUSE_RELAY_URL="ws://127.0.0.1:$PORT" MUSE_LINK_ID="$LINK" \
    MUSE_CLIENT_KEY="$DIR/client.key" timeout 25 "$BIN/muse-link" "$@"
}
pair_code() { python3 -c "import json; print(json.load(open('$DIR/data/pairing.json'))['code'])" 2>/dev/null; }

start_relay
start_agent
wait_connected 1 || { bad "harness: stack H failed to start"; echo "SUMMARY pass=$PASSN fail=$FAILN"; exit 1; }
CODE=$(pair_code)
env MUSE_RELAY_URL="ws://127.0.0.1:$PORT" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$DIR/client.key" MUSE_PAIRING_CODE="$CODE" \
  timeout 25 "$BIN/muse-link" state >/dev/null 2>&1 || { bad "harness: pairing failed"; echo "SUMMARY pass=$PASSN fail=$FAILN"; exit 1; }

# ---------- H1 (B1): UTF-16 / UTF-8 device reads ----------
python3 - "$DIR" <<'PYEOF'
import sys
d = sys.argv[1]
text = "install_status: OK\nAngelo.exe present \u2713\n"
open(f"{d}/f-utf8.txt", "w", encoding="utf-8").write(text)
open(f"{d}/f-utf16le.txt", "wb").write(b"\xff\xfe" + text.encode("utf-16-le"))
open(f"{d}/f-utf16be.txt", "wb").write(b"\xfe\xff" + text.encode("utf-16-be"))
open(f"{d}/f-utf16le-nobom.txt", "wb").write(text.encode("utf-16-le"))
PYEOF
for f in f-utf8 f-utf16le f-utf16be f-utf16le-nobom; do
  got=$(run_link read "$DIR/$f.txt" 2>/dev/null)
  want=$(cat "$DIR/f-utf8.txt")
  if [ "$got" = "$want" ]; then ok "H1 read $f returns identical text"; else bad "H1 read $f returns identical text (got: $got)"; fi
done

# ---------- H2 (B3): CLI misuse + stdin write ----------
out=$(printf 'piped content\n' | "$BIN/muse-link" write "$DIR/x.txt" 2>&1); ec=$?
if [ "$ec" != 0 ] && echo "$out" | grep -q "usage: muse-link write" && ! echo "$out" | grep -qi "panicked"; then
  ok "H2 write with piped stdin and no file arg: usage error, exit $ec, no panic"
else
  bad "H2 write with piped stdin and no file arg: usage error, no panic (ec=$ec out: $out)"
fi
out=$("$BIN/muse-link" read 2>&1); ec=$?
if [ "$ec" != 0 ] && echo "$out" | grep -q "usage: muse-link read" && ! echo "$out" | grep -qi "panicked"; then
  ok "H2 read with no path: usage error, exit $ec, no panic"
else
  bad "H2 read with no path: usage error, no panic (ec=$ec out: $out)"
fi
printf 'via stdin line\n' | run_link write "$DIR/stdin.txt" - >/dev/null 2>&1; ec=$?
got=$(run_link read "$DIR/stdin.txt" 2>/dev/null)
if [ "$ec" = 0 ] && [ "$got" = "via stdin line" ]; then
  ok "H2 write <path> - reads content from stdin and round-trips"
else
  bad "H2 write <path> - reads content from stdin and round-trips (ec=$ec got: $got)"
fi

# ---------- H3 (B4): wrong key -> named bad_signature class ----------
env MUSE_RELAY_URL="ws://127.0.0.1:1" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$DIR/wrong.key" timeout 5 "$BIN/muse-link" state >/dev/null 2>&1
t0=$(date +%s)
out=$(env MUSE_RELAY_URL="ws://127.0.0.1:$PORT" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$DIR/wrong.key" timeout 25 "$BIN/muse-link" state 2>&1); ec=$?
t1=$(date +%s)
if [ "$ec" = 1 ] && echo "$out" | grep -q "class=bad_signature" && [ $((t1-t0)) -lt 20 ]; then
  ok "H3 wrong-key state refused fast with class=bad_signature"
else
  bad "H3 wrong-key state refused fast with class=bad_signature (ec=$ec out: $out)"
fi

# ---------- H5 (F1): health output + device-side log ----------
out=$(run_link health 2>/dev/null); ec=$?
if [ "$ec" = 0 ] && echo "$out" | grep -q "^device=" \
   && echo "$out" | grep -q "recent link events" \
   && echo "$out" | grep -q " connected"; then
  ok "H5 health prints state + recent connection events"
else
  bad "H5 health prints state + recent connection events (ec=$ec out: $out)"
fi
if [ -s "$DIR/data/connection-log.jsonl" ] && grep -q '"event":"connected"' "$DIR/data/connection-log.jsonl" || grep -q '"event": "connected"' "$DIR/data/connection-log.jsonl" 2>/dev/null; then
  ok "H5 device data dir holds connection-log.jsonl with a connected event"
else
  bad "H5 device data dir holds connection-log.jsonl with a connected event"
fi

# ---------- H6 (F1): relay bounce recorded in history ----------
kill "$(cat "$DIR/relay.pid")" 2>/dev/null; sleep 3
start_relay
wait_connected 2 || echo "harness: agent did not reconnect" >&2
sleep 1
out=$(run_link health 2>/dev/null)
if echo "$out" | grep -q " disconnected" && echo "$out" | grep -q " connected"; then
  ok "H6 health history shows disconnected + connected across a relay bounce"
else
  bad "H6 health history shows disconnected + connected across a relay bounce (out: $out)"
fi

# ---------- H4 (B4): offline device -> named device_offline class ----------
kill "$(cat "$DIR/agent.pid")" 2>/dev/null; sleep 1
out=$(env MUSE_RELAY_URL="ws://127.0.0.1:$PORT" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$DIR/client.key" timeout 6 "$BIN/muse-link" state 2>&1); ec=$?
if echo "$out" | grep -q "class=device_offline" && ! echo "$out" | grep -q "class=bad_signature"; then
  ok "H4 offline state attempt is labelled class=device_offline (distinct from bad_signature)"
else
  bad "H4 offline state attempt is labelled class=device_offline (ec=$ec out: $out)"
fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
