#!/usr/bin/env bash
# run_tests_driver.sh — Muse PC persistent driver suite (6 checks).
#
# D1-D6 from SPEC_DRIVER.md, exercised against the local stack
# with jobs/pycom_driver.py as the resident driver (stdlib
# CPython, no Blender / SolidWorks needed):
#   D1 driver start sees the ready line
#   D2 ping round trip
#   D3 namespace persistence across calls (exec/eval 41 -> 42)
#   D4 error as data (exit 3), driver stays alive
#   D5 sw_attach without win32com/SolidWorks answers
#      ok:false + attached:false, driver stays alive
#   D6 driver stop kills the proc; a later call exits 5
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
DRIVER_PY="$SUITE_DIR/../../jobs/pycom_driver.py"
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-driver.XXXXXX")"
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
    MUSE_CLIENT_KEY="$dir/client.key" timeout 60 "$BIN/muse-link" "$@"
}
run_link_code() {
  local name=$1 code=$2; shift 2
  local dir="$SROOT/$name" port; port=$(cat "$dir/port")
  env MUSE_RELAY_URL="ws://127.0.0.1:$port" MUSE_LINK_ID="$LINK" \
    MUSE_CLIENT_KEY="$dir/client.key" MUSE_PAIRING_CODE="$code" \
    timeout 60 "$BIN/muse-link" "$@"
}
pair() { # pair <name>: state with the current code; returns CLI exit
  local name=$1 code; code=$(pair_code "$name")
  run_link_code "$name" "$code" state >/dev/null 2>&1
}
# json_field <json> <python-expr-on-d>: echoes repr of the expr
json_eval() {
  python3 -c "import json,sys; d=json.loads(sys.argv[1]); print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null
}

echo "driver suite: SROOT=$SROOT BIN=$BIN LINK=$LINK DRIVER_PY=$DRIVER_PY"

start_stack DR '{"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"ask"}}'
pair DR || echo "harness: pair DR failed" >&2

# D1: driver start against the local stack; ready line seen and
# the proc_id is reported in the driver_ready line.
start_out=$(run_link DR driver start -- python3 "$DRIVER_PY" 2>"$SROOT/d1.err")
start_rc=$?
DPID=$(echo "$start_out" | grep -o 'driver_ready proc_id=[^ ]*' | cut -d= -f2)
if [ "$start_rc" = 0 ] && [ -n "$DPID" ]; then ok D1; else bad D1; fi

# call <json>: echoes "<rc> <stdout>" for a driver call on $DPID
call() { out=$(run_link DR driver call "$DPID" "$1" 2>/dev/null); echo "$? $out"; }

# D2: ping round trip returns ok:true (and ONLY the response JSON
# on stdout: it must parse as one JSON object).
r=$(call '{"op":"ping"}'); rc=${r%% *}; body=${r#* }
if [ "$rc" = 0 ] && [ "$(json_eval "$body" "d['ok'] is True and d['pong'] is True")" = "True" ]; then
  ok D2; else bad D2; fi

# D3: persistence across calls: exec x=41, eval -> 41,
# exec x+=1, eval -> 42.
r=$(call '{"op":"exec","code":"x=41"}'); rc1=${r%% *}
r=$(call '{"op":"eval","expr":"x"}'); rc2=${r%% *}; v1=$(json_eval "${r#* }" "d['result']")
r=$(call '{"op":"exec","code":"x+=1"}'); rc3=${r%% *}
r=$(call '{"op":"eval","expr":"x"}'); rc4=${r%% *}; v2=$(json_eval "${r#* }" "d['result']")
if [ "$rc1" = 0 ] && [ "$rc2" = 0 ] && [ "$rc3" = 0 ] && [ "$rc4" = 0 ] \
   && [ "$v1" = "41" ] && [ "$v2" = "42" ]; then ok D3; else bad D3; fi

# D4: error as data: eval of an undefined name answers ok:false
# (CLI exit 3) and the driver stays alive (ping still ok).
r=$(call '{"op":"eval","expr":"definitely_undefined_name_xyz"}'); rc=${r%% *}; body=${r#* }
alive=$(call '{"op":"ping"}'); arc=${alive%% *}
if [ "$rc" = 3 ] && [ "$(json_eval "$body" "d['ok'] is False")" = "True" ] && [ "$arc" = 0 ]; then
  ok D4; else bad D4; fi

# D5: sw_attach on this machine (no win32com, no SolidWorks)
# answers ok:false with attached:false as data; driver alive.
r=$(call '{"op":"sw_attach"}'); rc=${r%% *}; body=${r#* }
alive=$(call '{"op":"ping"}'); arc=${alive%% *}
if [ "$rc" = 3 ] \
   && [ "$(json_eval "$body" "d['ok'] is False and d['attached'] is False")" = "True" ] \
   && [ "$arc" = 0 ]; then ok D5; else bad D5; fi

# D6: driver stop kills the proc: proc list shows it exited and a
# later call exits 5 (not found / exited before answering).
stop_out=$(run_link DR driver stop "$DPID" 2>/dev/null)
list6=$(run_link DR proc list 2>/dev/null | grep "^$DPID ")
r=$(call '{"op":"ping"}'); rc=${r%% *}
if echo "$stop_out" | grep -q "ok=true" \
   && echo "$list6" | grep -q "exited" \
   && [ "$rc" = 5 ]; then ok D6; else bad D6; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
