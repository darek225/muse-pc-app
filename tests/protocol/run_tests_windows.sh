#!/usr/bin/env bash
# run_tests_windows.sh — Muse PC window-management suite (6 checks).
#
# Linux contract for SPEC window ops: protocol, gui-tier gating,
# audit descriptors, clean platform errors, help text. Live
# Windows behavior (real window list, background snapshot,
# verified raise) is proven on the PC, not here.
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
SUITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RAW="node $SUITE_DIR/raw.js"
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-windows.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9610}
ALLOCATED=""
alloc_port() { PORT=$((PORT+1)); ALLOCATED=$PORT; }

cleanup() {
  for d in "$SROOT"/*/; do
    [ -f "$d/relay.pid" ] && kill "$(cat "$d/relay.pid")" 2>/dev/null
    [ -f "$d/agent.pid" ] && kill "$(cat "$d/agent.pid")" 2>/dev/null
    [ -f "$d/agent2.pid" ] && kill "$(cat "$d/agent2.pid")" 2>/dev/null
  done
}
trap cleanup EXIT

# start_stack <name> [tiers-json] [approval-timeout-s]
start_stack() {
  local name=$1 tiers=${2:-} atmo=${3:-}
  local dir="$SROOT/$name"; mkdir -p "$dir/data"
  alloc_port; local port=$ALLOCATED; echo "$port" > "$dir/port"
  if [ -n "$tiers" ]; then printf '%s' "$tiers" > "$dir/data/tiers.json"; fi
  RELAY_TOKEN="$MUSE_LINK_TOKEN" RELAY_ADDR="127.0.0.1:$port" RELAY_STATE="$dir/relay-state.json" \
    "$BIN/relay" > "$dir/relay.log" 2>&1 &
  echo $! > "$dir/relay.pid"
  start_agent "$name" "$atmo"
}
start_agent() {
  local name=$1 atmo=${2:-}
  local dir="$SROOT/$name" port; port=$(cat "$dir/port")
  local extra=()
  [ -n "$atmo" ] && extra=(MUSE_APPROVAL_TIMEOUT_S="$atmo")
  env MUSE_RELAY_URL="ws://127.0.0.1:$port" MUSE_LINK_ID="$LINK" \
    MUSE_AGENT_DATA="$dir/data" "${extra[@]}" \
    "$BIN/agent" > "$dir/agent.log" 2>&1 &
  echo $! > "$dir/agent.pid"
  wait_connected "$name" 1
}
# start a second agent (alternate data dir) on an existing stack
start_agent2() {
  local name=$1 datadir=$2
  local dir="$SROOT/$name" port; port=$(cat "$dir/port")
  mkdir -p "$dir/$datadir"
  env MUSE_RELAY_URL="ws://127.0.0.1:$port" MUSE_LINK_ID="$LINK" \
    MUSE_AGENT_DATA="$dir/$datadir" \
    "$BIN/agent" > "$dir/agent2.log" 2>&1 &
  echo $! > "$dir/agent2.pid"
}
kill_agent() { kill "$(cat "$SROOT/$1/agent.pid")" 2>/dev/null; sleep 0.5; }
kill_agent2() { kill "$(cat "$SROOT/$1/agent2.pid")" 2>/dev/null; sleep 0.5; }
# wait_connected <name> <min-occurrences of Connected in agent log>
wait_connected() {
  local name=$1 want=${2:-1} dir="$SROOT/$1" i n
  for i in $(seq 1 60); do
    n=$(grep -c "Connected" "$dir/agent.log" 2>/dev/null || true)
    [ "${n:-0}" -ge "$want" ] && return 0
    sleep 0.5
  done
  echo "harness: agent $name never connected" >&2; return 1
}
pair_code() { python3 -c "import json,sys; print(json.load(open('$SROOT/$1/data/pairing.json'))['code'])" 2>/dev/null; }
run_link() {
  local name=$1; shift
  local dir="$SROOT/$name" port; port=$(cat "$dir/port")
  env MUSE_RELAY_URL="ws://127.0.0.1:$port" MUSE_LINK_ID="$LINK" \
    MUSE_CLIENT_KEY="$dir/client.key" timeout 25 "$BIN/muse-link" "$@"
}
run_link_code() {
  local name=$1 code=$2; shift 2
  local dir="$SROOT/$name" port; port=$(cat "$dir/port")
  env MUSE_RELAY_URL="ws://127.0.0.1:$port" MUSE_LINK_ID="$LINK" \
    MUSE_CLIENT_KEY="$dir/client.key" MUSE_PAIRING_CODE="$code" \
    timeout 25 "$BIN/muse-link" "$@"
}
pair() { # pair <name>: state with the current code; returns CLI exit
  local name=$1 code; code=$(pair_code "$name")
  run_link_code "$name" "$code" state >/dev/null 2>&1
}
# run_gated <name> <pfx> <cli args...>: start a CLI in the background
run_gated() {
  local name=$1 pfx=$2; shift 2
  run_link "$name" "$@" > "$pfx.out" 2> "$pfx.err" &
  echo $! > "$pfx.pid"
}
wait_approval() { # echoes the approval id from the gated CLI stderr
  local pfx=$1 i id
  for i in $(seq 1 40); do
    id=$(grep -o 'approval required: id=[^ ]*' "$pfx.err" 2>/dev/null | head -1 | sed 's/.*id=//')
    [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 0.5
  done
  return 1
}
wait_exit() { # wait for a background pid file; echoes exit code
  local pid; pid=$(cat "$1.pid")
  wait "$pid" 2>/dev/null; echo $?
}
audit() { cat "$SROOT/$1/data/audit.jsonl" 2>/dev/null; }

echo "windows suite: SROOT=$SROOT BIN=$BIN LINK=$LINK"

# ============ Stack W1: gui=allow ================================
start_stack W1 '{"map":{"exec":"ask","file_read":"allow","file_write":"ask","gui":"allow"}}'
pair W1 || echo "harness: pair W1 failed" >&2
# WIN1: windows with gui=allow -> clean platform error, no panic
out=$(run_link W1 windows 2>&1); ec=$?
if [ "$ec" = 1 ] && echo "$out" | grep -q "gui not supported on this platform" \
   && ! echo "$out" | grep -qi "panic" && ! echo "$out" | grep -q "backtrace"; then
  ok WIN1; else bad WIN1; fi
# WIN3: window-raise of a nonexistent window -> clean error
out=$(run_link W1 window-raise "title:NoSuchWindowXYZ" 2>&1); ec=$?
if [ "$ec" = 1 ] && echo "$out" | grep -q "gui not supported on this platform" \
   && ! echo "$out" | grep -qi "panic"; then ok WIN3; else bad WIN3; fi
# WIN4: uia --window with a selector parses, clean error
out=$(run_link W1 uia --window "title:NoSuchWindowXYZ" 2>&1); ec=$?
if [ "$ec" = 1 ] && echo "$out" | grep -q "gui not supported on this platform" \
   && ! echo "$out" | grep -qi "panic"; then ok WIN4; else bad WIN4; fi

# ============ Stack W2: gui=ask ==================================
start_stack W2
pair W2 || echo "harness: pair W2 failed" >&2
# WIN2: window_list held for approval; platform error only after
run_gated W2 "$SROOT/win2" windows
id=$(wait_approval "$SROOT/win2")
mid=$(audit W2 | grep -c "gui_error" || true)
[ -n "$id" ] && run_link W2 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/win2")
aline=$(audit W2 | grep -n "approval_approved" | head -1 | cut -d: -f1)
gline=$(audit W2 | grep -n "gui_error" | grep "kind=window_list" | head -1 | cut -d: -f1)
if [ "$ec" = 1 ] && grep -q "gui not supported on this platform" "$SROOT/win2.err" \
   && [ "${mid:-0}" = 0 ] && [ -n "$aline" ] && [ -n "$gline" ] && [ "$aline" -lt "$gline" ]; then
  ok WIN2; else bad WIN2; fi

# WIN5: audits carry window_list / window_raise descriptor lines
# and no content blobs (>=100-char base64 alphabet runs)
win5=$(python3 - "$SROOT" <<'PYEOF'
import re, sys
sroot = sys.argv[1]
blob = re.compile(r'[A-Za-z0-9+/=]{100,}')
text = ""
for s in ("W1", "W2"):
    try:
        text += open(f"{sroot}/{s}/data/audit.jsonl").read()
    except FileNotFoundError:
        pass
ok = ("window_list" in text and "window_raise" in text
      and not blob.search(text))
print("ok" if ok else "bad")
PYEOF
)
if [ "$win5" = "ok" ]; then ok WIN5; else bad WIN5; fi

# WIN6: --help lists windows and window-raise
helpout=$("$BIN/muse-link" --help 2>&1); ec=$?
if [ "$ec" = 0 ] && echo "$helpout" | grep -q "windows" \
   && echo "$helpout" | grep -q "window-raise"; then ok WIN6; else bad WIN6; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
