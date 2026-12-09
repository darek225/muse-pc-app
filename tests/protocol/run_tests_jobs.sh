#!/usr/bin/env bash
# run_tests_jobs.sh — Muse PC long-job supervision suite (5 checks).
#
# J1-J4 from SPEC_LONG_JOBS.md (mid-run tail, detached starter,
# proc write secrecy, 2000-line ring tail) plus J5, the proc-kill
# process-tree termination regression from SPEC_PROCKILL.md.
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
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-jobs.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9510}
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

echo "jobs suite: SROOT=$SROOT BIN=$BIN LINK=$LINK"
MARKER="J5TICK${RANDOM}${RANDOM}"
cleanup_marker() { pkill -f "$MARKER" 2>/dev/null; }
trap 'cleanup_marker; cleanup' EXIT
proc_id_of() { grep -o 'proc_id=[^ ]*' "$1" 2>/dev/null | head -1 | cut -d= -f2; }

start_stack JB '{"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"ask"}}'
pair JB || echo "harness: pair JB failed" >&2
JBPORT=$(cat "$SROOT/JB/port")
direct_link() { # CLI without the timeout wrapper (J2 kills it)
  env MUSE_RELAY_URL="ws://127.0.0.1:$JBPORT" MUSE_LINK_ID="$LINK" \
    MUSE_CLIENT_KEY="$SROOT/JB/client.key" "$BIN/muse-link" "$@"
}

# J1: mid-run tail shows running + lines; after kill, tail shows
# exited with the retained lines.
run_gated JB "$SROOT/j1" proc-start echo line-1 ";" echo line-2 ";" echo line-3 ";" sleep 30
j1id=""
for i in $(seq 1 30); do
  j1id=$(proc_id_of "$SROOT/j1.out")
  [ -n "$j1id" ] && break; sleep 0.5
done
tail1=$(run_link JB proc tail "$j1id" 2>/dev/null)
run_link JB proc-kill "$j1id" > "$SROOT/j1kill.out" 2>/dev/null
wait_exit "$SROOT/j1" >/dev/null
tail1b=$(run_link JB proc tail "$j1id" 2>/dev/null)
if [ -n "$j1id" ] \
   && echo "$tail1" | head -1 | grep -q "found=true status=running" \
   && echo "$tail1" | grep -q "^line-1$" \
   && grep -q "ok=true" "$SROOT/j1kill.out" \
   && echo "$tail1b" | head -1 | grep -q "status=exited" \
   && echo "$tail1b" | grep -q "^line-1$"; then ok J1; else bad J1; fi

# J2: starter CLI killed before finish; a fresh CLI still lists
# the proc (exited, exit_code=3, timestamps) and tail recovers
# both lines with exit_code=3.
direct_link proc-start echo j2-line-a ";" echo j2-line-b ";" sleep 3 ";" exit 3 \
  > "$SROOT/j2.out" 2> "$SROOT/j2.err" &
j2pid=$!
j2id=""
for i in $(seq 1 30); do
  j2id=$(proc_id_of "$SROOT/j2.out")
  [ -n "$j2id" ] && break; sleep 0.5
done
kill "$j2pid" 2>/dev/null; wait "$j2pid" 2>/dev/null
sleep 5
list2=$(run_link JB proc-list 2>/dev/null | grep "^$j2id ")
tail2=$(run_link JB proc tail "$j2id" 2>/dev/null)
if [ -n "$j2id" ] \
   && echo "$list2" | grep -q "exited" \
   && echo "$list2" | grep -q "exit_code=3" \
   && echo "$list2" | grep -q "started_at=" \
   && echo "$list2" | grep -q "last_output_at=" \
   && echo "$tail2" | head -1 | grep -q "exit_code=3" \
   && echo "$tail2" | grep -q "^j2-line-a$" \
   && echo "$tail2" | grep -q "^j2-line-b$"; then ok J2; else bad J2; fi

# J3: proc write to cat echoes back; audit carries bytes only.
run_gated JB "$SROOT/j3" proc-start cat
j3id=""
for i in $(seq 1 30); do
  j3id=$(proc_id_of "$SROOT/j3.out")
  [ -n "$j3id" ] && break; sleep 0.5
done
TEXT18="j3secretline123456"
wout=$(run_link JB proc write "$j3id" "$TEXT18" 2>/dev/null)
sleep 1
tail3=$(run_link JB proc tail "$j3id" 2>/dev/null)
run_link JB proc-kill "$j3id" >/dev/null 2>&1
wait_exit "$SROOT/j3" >/dev/null
awrite=$(audit JB | grep '"action":"proc_write"' | tail -1)
leak=$(audit JB | grep -cF "$TEXT18" || true)
if [ -n "$j3id" ] && echo "$wout" | grep -q "ok=true bytes=19" \
   && echo "$tail3" | grep -q "^$TEXT18$" \
   && echo "$awrite" | grep -q "bytes=19" \
   && [ "${leak:-0}" = 0 ]; then ok J3; else bad J3; fi

# J4: 2500 lines emitted; tail 5000 returns exactly the retained
# 2000, first=501, last=2500.
run_link JB proc-start seq 1 2500 > "$SROOT/j4.out" 2>/dev/null
j4id=$(proc_id_of "$SROOT/j4.out")
tail4=$(run_link JB proc tail "$j4id" 5000 2>/dev/null)
n4=$(echo "$tail4" | tail -n +2 | grep -c .)
f4=$(echo "$tail4" | tail -n +2 | head -1)
l4=$(echo "$tail4" | tail -n +2 | tail -1)
if [ -n "$j4id" ] && [ "$n4" = 2000 ] && [ "$f4" = "501" ] && [ "$l4" = "2500" ]; then
  ok J4; else bad J4; fi

# J5: proc kill terminates the whole process tree (root sh ->
# python -> grandchild sh loop), verified: ack ok=true, entry
# exited, every recorded tree pid dead, tick count frozen,
# last_output_at identical in tail and list.
PYCMD="import subprocess,time; subprocess.Popen(['sh','-c','while true; do echo $MARKER; sleep 0.5; done']); time.sleep(120)"
run_gated JB "$SROOT/j5" proc-start "python3 -c \"$PYCMD\""
j5id=""
for i in $(seq 1 30); do
  j5id=$(proc_id_of "$SROOT/j5.out")
  [ -n "$j5id" ] && break; sleep 0.5
done
ticks=0
for i in $(seq 1 40); do
  ticks=$(run_link JB proc tail "$j5id" 2>/dev/null | grep -c "$MARKER" || true)
  [ "${ticks:-0}" -ge 2 ] && break; sleep 0.5
done
treepids=""
for p in $(pgrep -f "$MARKER" 2>/dev/null); do
  comm=$(cat "/proc/$p/comm" 2>/dev/null)
  case "$comm" in muse-link|timeout) continue;; esac
  treepids="$treepids $p"
done
kout=$(run_link JB proc-kill "$j5id" 2>/dev/null)
wait_exit "$SROOT/j5" >/dev/null
tail5=$(run_link JB proc tail "$j5id" 2>/dev/null)
list5=$(run_link JB proc-list 2>/dev/null | grep "^$j5id ")
ticks_at_kill=$(echo "$tail5" | grep -c "$MARKER" || true)
sleep 2
tail5b=$(run_link JB proc tail "$j5id" 2>/dev/null)
ticks_later=$(echo "$tail5b" | grep -c "$MARKER" || true)
alive=0
for p in $treepids; do
  if [ -d "/proc/$p" ]; then
    st=$(awk '{print $3}' "/proc/$p/stat" 2>/dev/null)
    [ "$st" != "Z" ] && alive=$((alive+1))
  fi
done
lo_tail=$(echo "$tail5" | head -1 | grep -o 'last_output_at=[^ ]*' | cut -d= -f2)
lo_list=$(echo "$list5" | grep -o 'last_output_at=[^ ]*' | cut -d= -f2)
if [ -n "$j5id" ] && [ -n "$treepids" ] \
   && echo "$kout" | grep -q "ok=true" \
   && echo "$tail5" | head -1 | grep -q "status=exited" \
   && echo "$list5" | grep -q "exited" \
   && [ "$alive" = 0 ] \
   && [ "${ticks_at_kill:-0}" -ge 2 ] && [ "${ticks_later:-0}" = "${ticks_at_kill:-0}" ] \
   && [ -n "$lo_tail" ] && [ "$lo_tail" = "$lo_list" ]; then ok J5; else bad J5; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
