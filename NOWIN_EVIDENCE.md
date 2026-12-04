# No-window spawns fix — evidence (2026-12-01)

Branch: `agent/no-window-spawns` @ f538215 (code), off master 26af600.
Trigger: Darek reported System32 cmd windows flashing on his PC
while chats iterated commands over the link; he approved the patch
in chat ("Patch the link app so windows can never pop up").

## Audit (spawn sites, before fix — all FAIL: no creation flags)

The device host spawns child processes in exactly three places,
all in link-core; no other crate spawns processes (desktop/agent/
cli/relay grepped: no Command usage):

1. `crates/link-core/src/exec.rs` — exec_stream: `cmd /C <cmd>`
   per exec call. The main flasher.
2. `crates/link-core/src/procs.rs` — ProcRegistry::start (long
   jobs / proc_start): same `cmd /C` builder.
3. `crates/link-core/src/mcp.rs` — McpHost::spawn: configured MCP
   server command (e.g. photoshop via `cmd /c npx`).

No STARTUPINFO is built by hand anywhere (tokio builds it
internally), so CREATE_NO_WINDOW is the whole mechanism.

## Fix

New shared helper `crates/link-core/src/spawn.rs`:
`no_window(&mut Command)` sets `creation_flags(CREATE_NO_WINDOW)`
(0x08000000) under cfg(windows), no-op elsewhere;
`SPAWN_CREATION_FLAGS` exposes the value for tests. All three
spawn sites route through it. Command semantics, piped stdio,
output capture and exit codes unchanged.

## Tests

- link-core unit: 33 passed / 0 failed (2026-11-30 baseline 31;
  +2 new spawn tests: off-Windows flags are 0, helper applies
  without panicking; the Windows-value pin test is cfg(windows)
  and compiles under the Windows target).
- Windows compile of the exact helper code for
  x86_64-pc-windows-msvc verified locally in a scratch crate
  (full workspace check is blocked on this VM only by ring's
  build script needing MSVC lib.exe); the real Windows compile
  gate passed in CI (below).
- Protocol suites (binaries built from this branch), all FAIL=0,
  matching the 2026-11-30 hardening counts exactly:
  phase3 30, input 13, jobs 5, jobs_stress 1, windows 6,
  api 15, liveness 4, cf 21, hardening 12.
  WSS suite not run against the production relay, per the
  standing hardening-pass constraint.

## CI

build-windows run 46788744790 (workflow_dispatch on the branch):
SUCCESS — workspace compile gate + Tauri release bundle + NSIS
installer artifact. Installer: `Muse PC_0.1.0_x64-setup.exe`,
3,726,001 bytes, SHA256
f93c1af662a45ed01a1813e9d0993d34bed1424cb2714486aab45f9d666d3951.

## Deploy + live verification (2026-12-01 ~20:57 ET)

Established route (RECOVERY.md §4 + linkfix precedent): installer
base64-transferred over the link to
`C:\Users\darek\muse-pc-jobs\`, decoded on the PC with SHA256
matching the CI artifact byte-for-byte, then a one-shot scheduled
task (interactive principal) ran deploy-nowin.ps1: stop muse-pc,
installer /S (exit 0), relaunch. Scripts kept in
~/workspace/muse-pc-ops/ (decode-nowin-setup.ps1, deploy-nowin.ps1,
arm-deploy-nowin.ps1); deploy log on the PC at
`C:\Users\darek\muse-pc-jobs\deploy-nowin.log`.

- Device downtime ~11 s (stopped 20:58:04 ET, running pid 31016
  20:58:19 ET); reconnected on its own.
- `muse-link health`: device=DAREK225, os=windows, paused=false,
  latest connection-log event = connected.
- Exec burst: 3 quick execs returned `nowin-burst-1/2/3`, exit 0
  (also visible as jobs in the app's own record panel).
- MCP: `mcp-list` against the restarted host returned tool lists
  for robloxstudio and photoshop — the photoshop server was
  freshly spawned by the new build via `cmd /c npx` and completed
  its handshake with no console window.
- Screenshot taken immediately after the burst
  (artifacts/nowin-verify-20261201.png): desktop shows only the
  Muse PC app (LINK: LIVE) and Photoshop with
  TShirt-Template-Front.psd open. No console window.
- `muse-link windows`: no cmd.exe / conhost / terminal /
  PowerShell window in the top-level window list.
- Photoshop was not touched; the Photoshop chat's session and
  documents survived the restart.
