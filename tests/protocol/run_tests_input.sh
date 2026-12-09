#!/usr/bin/env bash
# run_tests_input.sh — Muse PC GUI-input protocol suite (13 checks).
#
# Covers uia_action, raw input (click/type/key), pause and tier
# gating, typed-text secrecy, offline queue flush, and input_batch
# (single approval, stop-on-error, caps) from SPEC_GUI_INPUT.md.
# T1 note: on Linux there is no real UIA snapshot, so uia-act
# targets a synthetic snapshot id; the device still gates on the
# gui tier before reaching the platform layer, which is the
# ordering T1 asserts (approval_approved precedes gui_error).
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
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-input.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9410}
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

echo "input suite: SROOT=$SROOT BIN=$BIN LINK=$LINK"
guierr_count() { audit "$1" | grep -c "gui_error" || true; }
appr_count() { audit "$1" | grep -c "approval_requested" || true; }

# ============ Stack I1: gui=ask (default tiers) ==================
start_stack I1
pair I1 || echo "harness: pair I1 failed" >&2

# T1: uia-act approve_once -> platform error only AFTER approval.
# On Linux there is no real UIA snapshot (uia_snapshot itself is
# unsupported), so the act targets a synthetic snapshot id; the
# device still gates on the gui tier first and only then reaches
# the platform layer, which is exactly the ordering asserted here:
# audit approval_approved(gui) precedes gui_error kind=uia_action.
before=$(guierr_count I1)
run_gated I1 "$SROOT/t1" uia-act snap-t1 0 invoke
id=$(wait_approval "$SROOT/t1")
mid=$(guierr_count I1)
[ -n "$id" ] && run_link I1 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t1")
aline=$(audit I1 | grep -n "approval_approved" | grep "capability=gui" | head -1 | cut -d: -f1)
gline=$(audit I1 | grep -n "gui_error" | grep "kind=uia_action" | head -1 | cut -d: -f1)
if [ "$ec" = 1 ] && grep -q "gui not supported on this platform" "$SROOT/t1.err" \
   && [ "${mid:-0}" = "${before:-0}" ] \
   && [ -n "$aline" ] && [ -n "$gline" ] && [ "$aline" -lt "$gline" ]; then
  ok T1; else bad T1; fi

# T2: uia-act deny -> "approval denied", no new gui_error
before=$(guierr_count I1)
run_gated I1 "$SROOT/t2" uia-act snap-t1 0 invoke
id=$(wait_approval "$SROOT/t2")
[ -n "$id" ] && run_link I1 deny "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t2")
after=$(guierr_count I1)
if [ "$ec" = 1 ] && grep -q "approval denied" "$SROOT/t2.err" \
   && [ "${after:-0}" = "${before:-0}" ]; then ok T2; else bad T2; fi

# T3: input click approve_once -> platform error; exact detail
run_gated I1 "$SROOT/t3" input click 10 20
id=$(wait_approval "$SROOT/t3")
[ -n "$id" ] && run_link I1 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t3")
if [ "$ec" = 1 ] && grep -q "gui not supported on this platform" "$SROOT/t3.err" \
   && grep -q "detail=input click at (10, 20)" "$SROOT/t3.err"; then ok T3; else bad T3; fi

# T4: input type secrecy — detail is a char count; the typed text
# appears nowhere under the agent data dir.
SECRET4="aB3dE5gH7jK9mN1pQ3rS5tU"
run_gated I1 "$SROOT/t4" input type "$SECRET4"
id=$(wait_approval "$SROOT/t4")
[ -n "$id" ] && run_link I1 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t4")
leak=$(grep -rF "$SECRET4" "$SROOT/I1/data" 2>/dev/null | wc -l)
if [ "$ec" = 1 ] && grep -q "detail=input type 23 chars" "$SROOT/t4.err" \
   && [ "$leak" = 0 ]; then ok T4; else bad T4; fi

# T5: input key ctrl+l approve_once -> platform error; exact detail
run_gated I1 "$SROOT/t5" input key ctrl+l
id=$(wait_approval "$SROOT/t5")
[ -n "$id" ] && run_link I1 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t5")
if [ "$ec" = 1 ] && grep -q "gui not supported on this platform" "$SROOT/t5.err" \
   && grep -q "detail=input key ctrl+l" "$SROOT/t5.err"; then ok T5; else bad T5; fi

# T6: paused -> refused before any approval is raised
before=$(appr_count I1)
run_link I1 pause >/dev/null 2>&1
out=$(run_link I1 input click 10 20 2>&1); ec=$?
run_link I1 resume >/dev/null 2>&1
after=$(appr_count I1)
if [ "$ec" = 1 ] && echo "$out" | grep -q "link is paused" \
   && [ "${after:-0}" = "${before:-0}" ]; then ok T6; else bad T6; fi

# B1: batch [wait, click, type] under ONE approval; stops at the
# failing click; typed text never reaches the agent data dir.
TEXT17="12345678901234567"
printf '[{"kind":"wait","ms":10},{"kind":"click","x":10,"y":20},{"kind":"type","text":"%s"}]' "$TEXT17" > "$SROOT/b1.json"
before=$(appr_count I1)
run_gated I1 "$SROOT/b1" input-batch "$SROOT/b1.json"
id=$(wait_approval "$SROOT/b1")
[ -n "$id" ] && run_link I1 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/b1")
after=$(appr_count I1)
b1check=$(python3 - "$SROOT/b1.out" <<'PYEOF'
import json, sys
try:
    out = json.load(open(sys.argv[1]))
    ok = (len(out["results"]) == 2 and out["failed_index"] == 1
          and out["error"] == "gui not supported on this platform")
except Exception:
    ok = False
print("ok" if ok else "bad")
PYEOF
)
batchline=$(audit I1 | grep '"action":"input_batch"' | tail -1)
leak=$(grep -rF "$TEXT17" "$SROOT/I1/data" 2>/dev/null | wc -l)
if [ "$ec" = 1 ] && [ "$b1check" = "ok" ] \
   && grep -q "batch (3 steps): wait 10ms, click, type(17 chars)" "$SROOT/b1.err" \
   && [ $(( ${after:-0} - ${before:-0} )) = 1 ] \
   && echo "$batchline" | grep -q "done=1 failed_index=Some(1)" \
   && [ "$leak" = 0 ]; then ok B1; else bad B1; fi

# B2: batch deny -> "approval denied", no execution audit line
printf '[{"kind":"wait","ms":10},{"kind":"click","x":1,"y":2}]' > "$SROOT/b2.json"
before=$(audit I1 | grep -c '"action":"input_batch"' || true)
run_gated I1 "$SROOT/b2" input-batch "$SROOT/b2.json"
id=$(wait_approval "$SROOT/b2")
[ -n "$id" ] && run_link I1 deny "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/b2")
after=$(audit I1 | grep -c '"action":"input_batch"' || true)
if [ "$ec" = 1 ] && grep -q "approval denied" "$SROOT/b2.err" \
   && [ "${after:-0}" = "${before:-0}" ]; then ok B2; else bad B2; fi

# B3: all-wait batch -> exit 0, all results ok, failed_index null
printf '[{"kind":"wait","ms":10},{"kind":"wait","ms":20}]' > "$SROOT/b3.json"
run_gated I1 "$SROOT/b3" input-batch "$SROOT/b3.json"
id=$(wait_approval "$SROOT/b3")
[ -n "$id" ] && run_link I1 approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/b3")
b3check=$(python3 - "$SROOT/b3.out" <<'PYEOF'
import json, sys
try:
    out = json.load(open(sys.argv[1]))
    ok = (len(out["results"]) == 2 and all(r["ok"] for r in out["results"])
          and out["failed_index"] is None)
except Exception:
    ok = False
print("ok" if ok else "bad")
PYEOF
)
if [ "$ec" = 0 ] && [ "$b3check" = "ok" ]; then ok B3; else bad B3; fi

# B4: 51 steps refused BEFORE approval
python3 -c "import json; print(json.dumps([{'kind':'wait','ms':1}]*51))" > "$SROOT/b4.json"
before=$(appr_count I1)
out=$(run_link I1 input-batch "$SROOT/b4.json" 2>&1); ec=$?
after=$(appr_count I1)
if [ "$ec" = 1 ] && echo "$out" | grep -q "input_batch exceeds 50 steps (51 given)" \
   && [ "${after:-0}" = "${before:-0}" ]; then ok B4; else bad B4; fi

# ============ Stack I2: gui=allow ================================
start_stack I2 '{"map":{"exec":"ask","file_read":"allow","file_write":"ask","gui":"allow"}}'
pair I2 || echo "harness: pair I2 failed" >&2
out1=$(run_link I2 input click 10 20 2>&1); ec1=$?
out2=$(run_link I2 uia-act snap-t7 0 invoke 2>&1); ec2=$?
n=$(appr_count I2)
if [ "$ec1" = 1 ] && [ "$ec2" = 1 ] \
   && echo "$out1" | grep -q "gui not supported on this platform" \
   && echo "$out2" | grep -q "gui not supported on this platform" \
   && [ "${n:-0}" = 0 ]; then ok T7; else bad T7; fi

# ============ Stack I3: offline queue flush (gui=allow) ==========
start_stack I3 '{"map":{"exec":"ask","file_read":"allow","file_write":"ask","gui":"allow"}}'
pair I3 || echo "harness: pair I3 failed" >&2
kill_agent I3
run_gated I3 "$SROOT/t9" input click 10 20
sleep 2
note=$(grep -c "device offline" "$SROOT/t9.err" || true)
start_agent I3; wait_connected I3 2
ec=$(wait_exit "$SROOT/t9")
if [ "${note:-0}" -ge 1 ] && [ "$ec" = 1 ] \
   && grep -q "gui not supported on this platform" "$SROOT/t9.err"; then ok T9; else bad T9; fi

# ============ Stack I4: gui=never ================================
start_stack I4 '{"map":{"exec":"ask","file_read":"allow","file_write":"ask","gui":"never"}}'
pair I4 || echo "harness: pair I4 failed" >&2
out1=$(run_link I4 input click 10 20 2>&1); ec1=$?
out2=$(run_link I4 uia-act snap-t8 0 invoke 2>&1); ec2=$?
n=$(guierr_count I4)
if [ "$ec1" = 1 ] && [ "$ec2" = 1 ] \
   && echo "$out1" | grep -q "Gui is set to Never" \
   && echo "$out2" | grep -q "Gui is set to Never" \
   && [ "${n:-0}" = 0 ]; then ok T8; else bad T8; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
