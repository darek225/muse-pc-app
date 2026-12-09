#!/usr/bin/env bash
# run_tests_jobs_stress.sh — J4 stress: 10 iterations of the
# high-volume tail flow (proc-start `seq 1 2500`, then immediately
# after the starter CLI exits, proc tail 5000 must return exactly
# the retained 2000 lines, first=501, last=2500). Guards the
# EOF-gated ProcDone invariant in procs.rs.
#
# Contract: BIN env var = directory holding relay/agent/muse-link.
# Prints a J4-STRESS: <n>/10 line plus the standard PASS/FAIL and
# SUMMARY lines; exit code = FAIL count.
BIN="${BIN:?set BIN to the directory containing relay, agent and muse-link binaries}"
LINK="${MUSE_LINK_ID:-dev-link}"
# Relay token: the relay refuses to start and the agent/CLI refuse
# to run without an explicitly configured token (no default), so
# the suite sets a throwaway one for its local stack.
export MUSE_LINK_TOKEN="${MUSE_LINK_TOKEN:-local-suite-token}"
export MUSE_LINK_ID="$LINK"
SUITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RAW="node $SUITE_DIR/raw.js"
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-stress.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9710}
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

echo "jobs stress suite: SROOT=$SROOT BIN=$BIN LINK=$LINK"
start_stack ST '{"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"ask"}}'
pair ST || echo "harness: pair ST failed" >&2
good=0
for n in $(seq 1 10); do
  run_link ST proc-start seq 1 2500 > "$SROOT/iter.out" 2>/dev/null
  pid=$(grep -o 'proc_id=[^ ]*' "$SROOT/iter.out" | head -1 | cut -d= -f2)
  t=$(run_link ST proc tail "$pid" 5000 2>/dev/null)
  cnt=$(echo "$t" | tail -n +2 | grep -c .)
  first=$(echo "$t" | tail -n +2 | head -1)
  last=$(echo "$t" | tail -n +2 | tail -1)
  echo "iter $n: lines=$cnt first=$first last=$last"
  if [ "$cnt" = 2000 ] && [ "$first" = "501" ] && [ "$last" = "2500" ]; then
    good=$((good+1))
  fi
done
echo "J4-STRESS: $good/10"
if [ "$good" = 10 ]; then ok J4-stress; else bad J4-stress; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
