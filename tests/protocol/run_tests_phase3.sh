#!/usr/bin/env bash
# run_tests_phase3.sh — Muse PC Phase 3 protocol suite (30 checks).
#
# Covers: signed approvals (approve-once / deny / approve-always /
# timeout), pause kill switch, file write+shadow+read+list, proc
# basics, MCP echo, pairing (rotation, re-pair pin replacement,
# device TOFU), Slice E signing gates (keyless bootstrap, unsigned
# refusal, tampered/wrong-key signatures), Slice F relay
# persistence across restart, secret hygiene in audit logs, GUI
# tier behavior on a non-GUI platform (P1/P3/P4/P5), and the
# pairing-race regressions (Q1 pre-device rejection, Q3 offline
# queue flush).
#
# Contract: BIN env var = directory holding relay/agent/muse-link.
# Prints one PASS:/FAIL: line per check and a final SUMMARY line;
# exit code = FAIL count. Self-contained: every stack gets its own
# relay+agent on its own port with fresh temp dirs, and the harness
# waits for the agent's Connected event before pairing (required
# sequencing: a client that races the device's first hello is
# rejected by the relay, see RACE_EVIDENCE.md).
BIN="${BIN:?set BIN to the directory containing relay, agent and muse-link binaries}"
LINK="${MUSE_LINK_ID:-dev-link}"
# Relay token: the relay refuses to start and the agent/CLI refuse
# to run without an explicitly configured token (no default), so
# the suite sets a throwaway one for its local stack.
export MUSE_LINK_TOKEN="${MUSE_LINK_TOKEN:-local-suite-token}"
export MUSE_LINK_ID="$LINK"
SUITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RAW="node $SUITE_DIR/raw.js"
SROOT="$(mktemp -d "${TMPDIR:-/tmp}/muse-phase3.XXXXXX")"
PASSN=0; FAILN=0
ok()  { echo "PASS: $1"; PASSN=$((PASSN+1)); }
bad() { echo "FAIL: $1"; FAILN=$((FAILN+1)); }
PORT=${PORT_BASE:-9310}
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

echo "phase3 suite: SROOT=$SROOT BIN=$BIN LINK=$LINK"

# ================= Stack A: approvals, files, proc, mcp ==========
A_TIERS_MCP="$SROOT/A-mcp.json"
start_stack A
# MCP echo server config must exist before the agent starts.
printf '[{"name":"echo","command":"node","args":["%s/echo-mcp.js"]}]' "$SUITE_DIR" \
  > "$SROOT/A/data/mcp_servers.json"
kill_agent A; sleep 0.5; start_agent A
pair A || echo "harness: pair A failed" >&2

# test1: approve-once signed exec
run_gated A "$SROOT/t1" exec echo hi-approval
id=$(wait_approval "$SROOT/t1")
[ -n "$id" ] && run_link A approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t1")
if [ "$ec" = 0 ] && grep -q "hi-approval" "$SROOT/t1.out"; then ok test1; else bad test1; fi

# test2: deny — side effect must not happen
rm -f "$SROOT/deny-target"
run_gated A "$SROOT/t2" exec touch "$SROOT/deny-target"
id=$(wait_approval "$SROOT/t2")
[ -n "$id" ] && run_link A deny "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t2")
if [ "$ec" = 1 ] && grep -q "approval denied" "$SROOT/t2.err" && [ ! -e "$SROOT/deny-target" ]; then ok test2; else bad test2; fi

# test3: approve --always persists tiers; second exec unprompted
run_gated A "$SROOT/t3" exec echo hi-first
id=$(wait_approval "$SROOT/t3")
[ -n "$id" ] && run_link A approve --always "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/t3")
out2=$(run_link A exec echo hi-second 2>/dev/null); ec2=$?
tiers=$(cat "$SROOT/A/data/tiers.json" 2>/dev/null)
if [ "$ec" = 0 ] && [ "$ec2" = 0 ] && [ "$out2" = "hi-second" ] \
   && python3 -c "import json,sys; sys.exit(0 if json.loads('''$tiers''')['map'].get('exec')=='allow' else 1)" 2>/dev/null; then
  ok test3; else bad test3; fi

# test5-pause: signed pause refuses exec before any approval
run_link A pause >/dev/null 2>&1
out=$(run_link A exec echo should-not-run 2>&1); ec=$?
run_link A resume >/dev/null 2>&1
if [ "$ec" = 1 ] && echo "$out" | grep -q "link is paused"; then ok test5-pause; else bad test5-pause; fi

# test5-files: write v1, write v2 (shadow), read back v2, list
printf 'hello-v1' > "$SROOT/v1.txt"; printf 'hello-v2' > "$SROOT/v2.txt"
target="$SROOT/A-files/sign-file.txt"; mkdir -p "$SROOT/A-files"
run_gated A "$SROOT/w1" write "$target" "$SROOT/v1.txt"
id=$(wait_approval "$SROOT/w1"); [ -n "$id" ] && run_link A approve "$id" >/dev/null 2>&1
wait_exit "$SROOT/w1" >/dev/null
run_gated A "$SROOT/w2" write "$target" "$SROOT/v2.txt"
id=$(wait_approval "$SROOT/w2"); [ -n "$id" ] && run_link A approve "$id" >/dev/null 2>&1
wait_exit "$SROOT/w2" >/dev/null
shadow=$(grep -o 'shadow: [^)]*' "$SROOT/w2.out" | sed 's/shadow: //')
readback=$(run_link A read "$target" 2>/dev/null)
listhits=$(run_link A list "$SROOT/A-files" 2>/dev/null | grep -c "sign-file.txt")
if [ -n "$shadow" ] && [ "$shadow" != "none" ] && [ "$readback" = "hello-v2" ] && [ "$listhits" -ge 1 ]; then
  ok test5-files; else bad test5-files; fi

# test7: proc start/list/kill
run_gated A "$SROOT/t7" proc-start echo proc-hello ";" sleep 25
pid7=""
for i in $(seq 1 30); do
  pid7=$(grep -o 'proc_id=[^ ]*' "$SROOT/t7.out" 2>/dev/null | head -1 | cut -d= -f2)
  [ -n "$pid7" ] && grep -q "proc-hello" "$SROOT/t7.out" && break
  sleep 0.5
done
list7=$(run_link A proc-list 2>/dev/null)
run_link A proc-kill "$pid7" > "$SROOT/t7kill.out" 2>/dev/null
wait_exit "$SROOT/t7" >/dev/null
if [ -n "$pid7" ] && echo "$list7" | grep -q "$pid7" \
   && grep -q "ok=true" "$SROOT/t7kill.out"; then ok test7; else bad test7; fi

# test8: mcp list + call against the echo server (exec tier is
# Allow on stack A after test3, so no approval is needed)
mcp_list=$(run_link A mcp-list 2>/dev/null)
mcp_call=$(run_link A mcp-call echo echo '{"hello":"world"}' 2>/dev/null)
if echo "$mcp_list" | grep -q "server: echo" \
   && echo "$mcp_list" | grep -q "tool: echo:echo" \
   && echo "$mcp_call" | grep -q "hello"; then ok test8; else bad test8; fi

# ================= Stack T: approval timeout =====================
start_stack T "" 5
pair T || echo "harness: pair T failed" >&2
t0=$(date +%s)
out=$(run_link T exec echo never-approved 2>&1); ec=$?
t1=$(date +%s)
if [ "$ec" = 1 ] && echo "$out" | grep -q "approval timed out" && [ $((t1-t0)) -lt 25 ]; then
  ok test4; else bad test4; fi

# ================= Stack G: pairing + re-pair ====================
start_stack G
code0=$(pair_code G)
wrong=$(python3 -c "c='$code0'; print(('1' if c[0]!='1' else '2')+c[1:])")
run_link G state >/dev/null 2>&1; ec_nocode=$?
run_link_code G "$wrong" state >/dev/null 2>&1; ec_wrong=$?
run_link_code G "$code0" state >/dev/null 2>&1; ec_right=$?
run_link G state >/dev/null 2>&1; ec_post=$?
code1=""
for i in $(seq 1 20); do code1=$(pair_code G); [ -n "$code1" ] && [ "$code1" != "$code0" ] && break; sleep 0.5; done
if [ "$ec_nocode" != 0 ] && [ "$ec_wrong" != 0 ] && [ "$ec_right" = 0 ] \
   && [ "$ec_post" = 0 ] && [ -n "$code1" ] && [ "$code1" != "$code0" ]; then
  ok test6-pairing; else bad test6-pairing; fi

# test6c: re-pair with the rotated code and a NEW client key; the
# old key's signed frames must then fail with "bad signature".
gport=$(cat "$SROOT/G/port")
newkey="$SROOT/G/client2.key"
# Generate the new key by letting a throwaway CLI invocation create
# it, pointed at a dead port (key creation happens before connect).
env MUSE_RELAY_URL="ws://127.0.0.1:1" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$newkey" timeout 5 "$BIN/muse-link" state >/dev/null 2>&1
rawout=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$gport" --link "$LINK" \
  --code "$code1" --keyfile "$newkey" \
  --send '{"type":"state_get","id":"raw6c"}' --match '"type":"state"' --timeout 15000 2>&1)
rawec=$?
sleep 1
oldout=$(env MUSE_RELAY_URL="ws://127.0.0.1:$gport" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$SROOT/G/client.key" timeout 25 "$BIN/muse-link" exec echo old-key-should-fail 2>&1)
oldec=$?
if [ "$rawec" = 0 ] && [ "$oldec" = 1 ] && echo "$oldout" | grep -q "bad signature"; then
  ok test6c-replace; else bad test6c-replace; fi

# ================= Stack H: device TOFU ==========================
start_stack H
pair H || echo "harness: pair H failed" >&2
kill_agent H
start_agent2 H data2
sleep 3
mismatch=$(grep -c "device pubkey mismatch" "$SROOT/H/relay.log" || true)
hport=$(cat "$SROOT/H/port")
env MUSE_RELAY_URL="ws://127.0.0.1:$hport" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$SROOT/H/client.key" timeout 8 "$BIN/muse-link" state >/dev/null 2>&1
ec_wrongdev=$?
kill_agent2 H
start_agent H; wait_connected H 2
run_link H state >/dev/null 2>&1; ec_back=$?
if [ "${mismatch:-0}" -ge 1 ] && [ "$ec_wrongdev" = 124 ] && [ "$ec_back" = 0 ]; then
  ok test6b; else bad test6b; fi

# ================= Stack E: signing gates ========================
start_stack E '{"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"ask"}}'
eport=$(cat "$SROOT/E/port")
ecode=$(pair_code E)
# E2a: keyless raw client pairs (no pubkey); unsigned exec runs.
rawout=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$eport" --link "$LINK" \
  --code "$ecode" \
  --send '{"type":"exec","id":"e2a1","cmd":"echo e2a-ran","timeout_s":30}' \
  --match '"type":"exec_done"' --timeout 15000 2>&1); rawec=$?
if [ "$rawec" = 0 ] && echo "$rawout" | grep -q "e2a-ran"; then ok testE2a; else bad testE2a; fi

# Keyed pairing (rotates the code again, sets the client pin).
pair E || echo "harness: pair E failed" >&2
# E2b: keyless unsigned exec is now refused; no side effect.
rm -f "$SROOT/e2b-target"
rawout=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$eport" --link "$LINK" \
  --send "{\"type\":\"exec\",\"id\":\"e2b1\",\"cmd\":\"touch $SROOT/e2b-target\",\"timeout_s\":30}" \
  --match 'refused: unsigned request' --timeout 15000 2>&1); rawec=$?
sigref=$(audit E | grep -c "sig_refused" || true)
if [ "$rawec" = 0 ] && [ ! -e "$SROOT/e2b-target" ] && [ "${sigref:-0}" -ge 1 ]; then
  ok testE2b; else bad testE2b; fi

# E3: valid signed exec runs; tampered payload and wrong-key
# signature are refused "bad signature"; forged commands never ran.
rm -f "$SROOT/e3-valid" "$SROOT/e3-forged" "$SROOT/e3-other"
r1=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$eport" --link "$LINK" \
  --keyfile "$SROOT/E/client.key" \
  --send "@SIGNED:{\"type\":\"exec\",\"id\":\"e3a\",\"cmd\":\"touch $SROOT/e3-valid\",\"timeout_s\":30}" \
  --match '"type":"exec_done"' --timeout 15000 2>&1); e1=$?
r2=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$eport" --link "$LINK" \
  --keyfile "$SROOT/E/client.key" \
  --send "@TAMPER:{\"type\":\"exec\",\"id\":\"e3b\",\"cmd\":\"touch $SROOT/e3-forged\",\"timeout_s\":30}" \
  --match 'bad signature' --timeout 15000 2>&1); e2=$?
r3=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$eport" --link "$LINK" \
  --keyfile "$SROOT/E/client.key" \
  --send "@WRONGKEY:{\"type\":\"exec\",\"id\":\"e3c\",\"cmd\":\"touch $SROOT/e3-other\",\"timeout_s\":30}" \
  --match 'bad signature' --timeout 15000 2>&1); e3=$?
sleep 0.5
if [ "$e1" = 0 ] && [ "$e2" = 0 ] && [ "$e3" = 0 ] \
   && [ -e "$SROOT/e3-valid" ] && [ ! -e "$SROOT/e3-forged" ] && [ ! -e "$SROOT/e3-other" ]; then
  ok testE3; else bad testE3; fi

# E4: plain unsigned exec frame on the keyed client's own
# connection is refused "refused: unsigned request".
rm -f "$SROOT/e4-target"
r4=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$eport" --link "$LINK" \
  --keyfile "$SROOT/E/client.key" --plain \
  --send "{\"type\":\"exec\",\"id\":\"e4a\",\"cmd\":\"touch $SROOT/e4-target\",\"timeout_s\":30}" \
  --match 'refused: unsigned request' --timeout 15000 2>&1); e4=$?
if [ "$e4" = 0 ] && [ ! -e "$SROOT/e4-target" ]; then ok testE4; else bad testE4; fi

# ================= Stack F: relay persistence ====================
start_stack F
pair F || echo "harness: pair F failed" >&2
run_link F state >/dev/null 2>&1; ec_pre=$?
fport=$(cat "$SROOT/F/port")
fcode=$(pair_code F)
fclient=$(cat "$SROOT/F/client.key")
fdevice=$(cat "$SROOT/F/data/device.key")
# Restart the relay with the same RELAY_STATE; agent reconnects.
kill "$(cat "$SROOT/F/relay.pid")" 2>/dev/null; sleep 0.5
RELAY_TOKEN="$MUSE_LINK_TOKEN" RELAY_ADDR="127.0.0.1:$fport" RELAY_STATE="$SROOT/F/relay-state.json" \
  "$BIN/relay" > "$SROOT/F/relay2.log" 2>&1 &
echo $! > "$SROOT/F/relay.pid"
wait_connected F 2
run_link F state >/dev/null 2>&1; ec_f1=$?
if [ "$ec_pre" = 0 ] && [ "$ec_f1" = 0 ] && grep -q "persisted link" "$SROOT/F/relay2.log"; then
  ok testF1; else bad testF1; fi
# F2: a wrong-key device is rejected after restart; the pinned
# device reconnects and answers.
kill_agent F
start_agent2 F data2
sleep 3
mismatch=$(grep -c "device pubkey mismatch" "$SROOT/F/relay2.log" || true)
kill_agent2 F
start_agent F; wait_connected F 3
run_link F state >/dev/null 2>&1; ec_f2=$?
if [ "${mismatch:-0}" -ge 1 ] && [ "$ec_f2" = 0 ]; then ok testF2; else bad testF2; fi
# F3: relay-state.json shape + no secrets.
f3=$(python3 - "$SROOT/F/relay-state.json" "$LINK" "$fcode" "$fclient" "$fdevice" <<'PYEOF'
import json, sys
path, link, code, client, device = sys.argv[1:6]
text = open(path).read()
state = json.loads(text)
entry = state.get(link, {})
want = {"device_pubkey", "paired", "client_pubkey", "pairing_completed_pending"}
ok = set(entry.keys()) == want and code not in text and client not in text and device not in text
print("ok" if ok else "bad")
PYEOF
)
if [ "$f3" = "ok" ]; then ok testF3; else bad testF3; fi

# E6: no stack's audit.jsonl contains client or device secret hex.
leak=0
for s in A T G H E F; do
  for kf in "$SROOT/$s/client.key" "$SROOT/$s/data/device.key"; do
    [ -f "$kf" ] || continue
    secret=$(cat "$kf")
    for s2 in A T G H E F; do
      [ -f "$SROOT/$s2/data/audit.jsonl" ] || continue
      grep -qF "$secret" "$SROOT/$s2/data/audit.jsonl" && leak=1
    done
  done
done
if [ "$leak" = 0 ]; then ok testE6; else bad testE6; fi

# ================= Stack P: GUI on Linux (gui=allow) ==============
start_stack P '{"map":{"exec":"ask","file_read":"allow","file_write":"ask","gui":"allow"}}'
pair P || echo "harness: pair P failed" >&2
out=$(run_link P uia 2>&1); ec=$?
if [ "$ec" = 1 ] && echo "$out" | grep -q "gui not supported on this platform" \
   && ! echo "$out" | grep -qi "panic"; then ok testP1-uia; else bad testP1-uia; fi
out=$(run_link P shot "$SROOT/p-shot.png" 2>&1); ec=$?
if [ "$ec" = 1 ] && echo "$out" | grep -q "gui not supported on this platform" \
   && ! echo "$out" | grep -qi "panic"; then ok testP1-shot; else bad testP1-shot; fi
run_link P state >/dev/null 2>&1; ec=$?
if [ "$ec" = 0 ]; then ok testP1-alive; else bad testP1-alive; fi

# ================= Stack N: gui=never =============================
start_stack N '{"map":{"exec":"ask","file_read":"allow","file_write":"ask","gui":"never"}}'
pair N || echo "harness: pair N failed" >&2
out=$(run_link N uia 2>&1); ec=$?
if [ "$ec" = 1 ] && echo "$out" | grep -q "refused: Gui is set to Never on this PC"; then
  ok testP3-never-uia; else bad testP3-never-uia; fi
out=$(run_link N shot "$SROOT/n-shot.png" 2>&1); ec=$?
guierr=$(audit N | grep -c "gui_error" || true)
if [ "$ec" = 1 ] && echo "$out" | grep -q "refused: Gui is set to Never on this PC" \
   && [ "${guierr:-0}" = 0 ]; then ok testP3-never-shot; else bad testP3-never-shot; fi

# ================= Stack S: gui=ask + unsigned ===================
start_stack S
pair S || echo "harness: pair S failed" >&2
run_gated S "$SROOT/p3ask" shot "$SROOT/s-shot.png"
id=$(wait_approval "$SROOT/p3ask")
capok=0; grep -q "capability=gui" "$SROOT/p3ask.err" && capok=1
[ -n "$id" ] && run_link S approve "$id" >/dev/null 2>&1
ec=$(wait_exit "$SROOT/p3ask")
aline=$(audit S | grep -n "approval_approved" | head -1 | cut -d: -f1)
gline=$(audit S | grep -n "gui_error" | head -1 | cut -d: -f1)
if [ "$ec" = 1 ] && [ "$capok" = 1 ] && grep -q "gui not supported on this platform" "$SROOT/p3ask.err" \
   && [ -n "$aline" ] && [ -n "$gline" ] && [ "$aline" -lt "$gline" ]; then
  ok testP3-ask; else bad testP3-ask; fi
# P3-unsigned: pin exists; a raw unsigned screenshot frame is
# refused and audited as sig_refused type=screenshot.
sport=$(cat "$SROOT/S/port")
rawout=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$sport" --link "$LINK" \
  --send '{"type":"screenshot","id":"p3u1"}' \
  --match 'refused: unsigned request' --timeout 15000 2>&1); rawec=$?
sigu=$(audit S | grep "sig_refused" | grep -c "type=screenshot" || true)
if [ "$rawec" = 0 ] && [ "${sigu:-0}" -ge 1 ]; then ok testP3-unsigned; else bad testP3-unsigned; fi

# P4: GUI-stack audits carry no content blobs; pairing.json shape.
p4=$(python3 - "$SROOT" <<'PYEOF'
import json, re, sys
sroot = sys.argv[1]
blob = re.compile(r'[A-Za-z0-9+/=]{100,}')
bad = False
for s in ("P", "N", "S"):
    try:
        text = open(f"{sroot}/{s}/data/audit.jsonl").read()
    except FileNotFoundError:
        continue
    if blob.search(text) or "png_b64" in text or "screenshot_data" in text:
        bad = True
try:
    pairing = json.load(open(f"{sroot}/P/data/pairing.json"))
    if set(pairing.keys()) != {"code", "link_id"}:
        bad = True
except Exception:
    bad = True
print("bad" if bad else "ok")
PYEOF
)
if [ "$p4" = "ok" ]; then ok testP4; else bad testP4; fi

# P5: --help lists uia and shot.
helpout=$("$BIN/muse-link" --help 2>&1); ec=$?
if [ "$ec" = 0 ] && echo "$helpout" | grep -q "uia" && echo "$helpout" | grep -q "shot"; then
  ok testP5; else bad testP5; fi

# ================= Stack J: Q1 pre-device rejection ==============
mkdir -p "$SROOT/J"
alloc_port; jport=$ALLOCATED; echo "$jport" > "$SROOT/J/port"
RELAY_TOKEN="$MUSE_LINK_TOKEN" RELAY_ADDR="127.0.0.1:$jport" RELAY_STATE="$SROOT/J/relay-state.json" \
  "$BIN/relay" > "$SROOT/J/relay.log" 2>&1 &
echo $! > "$SROOT/J/relay.pid"
sleep 0.5
r1=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$jport" --link "$LINK" \
  --code 123456 --timeout 8000 2>&1); e1=$?
r2=$(node "$SUITE_DIR/raw.js" --url "ws://127.0.0.1:$jport" --link "$LINK" \
  --timeout 8000 2>&1); e2=$?
env MUSE_RELAY_URL="ws://127.0.0.1:$jport" MUSE_LINK_ID="$LINK" \
  MUSE_CLIENT_KEY="$SROOT/J/client.key" timeout 10 "$BIN/muse-link" state >/dev/null 2>&1
e3=$?
notann=$(grep -c "has not announced a code yet" "$SROOT/J/relay.log" || true)
if [ "$e1" = 3 ] && echo "$r1" | grep -q "CLOSED" && ! echo "$r1" | grep -q '"type":"welcome"' \
   && [ "$e2" = 3 ] && echo "$r2" | grep -q "CLOSED" \
   && [ "$e3" != 0 ] && [ "${notann:-0}" -ge 1 ]; then ok testQ1; else bad testQ1; fi

# ================= Stack K: Q3 offline queue flush ===============
start_stack K '{"map":{"exec":"allow","file_read":"allow","file_write":"ask","gui":"ask"}}'
pair K || echo "harness: pair K failed" >&2
kill_agent K
run_gated K "$SROOT/q3" exec echo q3-queued
sleep 2
note=$(grep -c "device offline" "$SROOT/q3.err" || true)
start_agent K; wait_connected K 2
ec=$(wait_exit "$SROOT/q3")
if [ "${note:-0}" -ge 1 ] && [ "$ec" = 0 ] && grep -q "q3-queued" "$SROOT/q3.out"; then
  ok testQ3; else bad testQ3; fi

echo "================ SUMMARY: PASS=$PASSN FAIL=$FAILN ================"
exit "$FAILN"
