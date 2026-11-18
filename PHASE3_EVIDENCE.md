# Phase 3 GUI build evidence — branch agent/20261118-muse-pc-phase3

Date: 2026-11-18. Contract: ~/workspace/muse-pc-app/SPEC_PHASE3_GUI.md
(UIA snapshot + screenshot behind a new `gui` tier; base master
25d23db). Commits: c02534a (implementation), 41c2752 (Cargo.lock),
2392e88 + ba2b341 (Windows compile fixes from CI, below).
No claim below stands without a transcript or an exit code in
this file. Suite harness: ~/workspace/.tmp-build/phase3-assets/
(run_tests_phase3.sh + raw.js + echo-mcp.js); binaries from the
desktop-excluded offline copy build in
~/workspace/.tmp-build/phase3-copy.

## What was built

- Protocol (link-core protocol.rs, additive): `UiaSnapshot
  {id, max_nodes?}`, `UiaTree {id, json, node_count, truncated}`,
  `Screenshot {id, max_width?}`, `ScreenshotData {id, png_b64,
  width, height}`.
- `gui` tier: `Capability::Gui`, default **Ask**, persisted in
  tiers.json like the others; approval requests and audit lines
  carry capability string `"gui"`.
- link-core `gui.rs`: async entry points run the platform work in
  `tokio::task::spawn_blocking` with COM initialized on that
  thread. Windows (`#[cfg(windows)]`): UIA tree walk from the
  foreground window (desktop root fallback) via the RawView
  walker; GDI BitBlt capture of the virtual screen, BGRA->RGBA,
  downscale to max width (default 1280) with the `image` crate,
  PNG encode (png feature only). Node JSON shape (stable):
  `{name, control_type, automation_id, class_name,
  rect:[x,y,w,h], enabled, offscreen, children:[...]}`; default
  cap 400 nodes, `truncated=true` when the cap (or the depth
  guard, 64) cuts the walk. Non-Windows: both entry points
  return `Err("gui not supported on this platform")`.
- Windows deps are target-gated in link-core's Cargo.toml:
  `windows` 0.58 (Win32_Foundation, Win32_UI_Accessibility,
  Win32_Graphics_Gdi, Win32_UI_WindowsAndMessaging,
  Win32_System_Com) and `image` 0.25 (default-features off, png
  only). Linux builds never compile them.
- Device dispatch (device.rs): UiaSnapshot/Screenshot spawn
  per-request tasks gated by pause + `gui` tier + approvals +
  the Slice E signing gate exactly like exec (both are in
  `is_request_msg`, so unsigned copies are refused once a client
  pin exists). Audit records counts only: `uia_snapshot` ->
  `nodes=N truncated=B`; `screenshot` -> `width=W height=H
  bytes=N`; platform/usage errors -> `gui_error kind=... msg=...`
  (static strings, no content). Base64 encode/decode is
  hand-rolled in gui.rs (no new non-Windows dependency).
- Relay: `uia_snapshot`/`screenshot` added to the offline-queue
  request list (signed envelopes were already covered).
- CLI: `muse-link uia [--max-nodes N]` prints the tree JSON;
  `muse-link shot [out.png] [--max-width N]` writes the PNG
  (default screenshot.png) and prints dimensions + bytes;
  `--help` prints the full subcommand list including both.
- Agent crate: no change needed — it has no dispatch of its own;
  it runs link-core's Device, which gained the new arms.
- CI workflow: the binaries artifact now also uploads
  app/Cargo.lock (the runner-resolved lock, for auditability).

## Cargo.lock note

The committed lock was stale-incomplete before this slice (it
never covered the desktop/tauri tree). The lock committed in
41c2752 is the first complete workspace resolution, produced by
cargo against the rsproxy mirror: it ADDS the desktop tree plus
`windows` 0.58.0 and `image` 0.25.10 and their transitive deps.
Verified: no pre-existing Linux dependency changed version
(tokio 1.54.1, serde 1.0.229, serde_json 1.0.154, anyhow
1.0.104, ed25519-dalek 2.2.0, tokio-tungstenite 0.26.2, rand
0.8.8 — identical before/after), and `cargo tree --offline`
accepts the lock.

## Gate results (exact exit codes)

| Gate | Result |
|---|---|
| cargo build (desktop-excluded copy, --offline), copy manifest strips the cfg(windows) deps only | **exit 0** (twice: with the old lock and with the committed complete lock; the stripped deps are referenced only under `#[cfg(windows)]`, so the Linux code paths compiled are identical) |
| Live suite run 4 (19 baseline + 9 Phase 3 tests) | **PASS=28 FAIL=0**, suite exit 0, ~105s |
| npm UI build | not applicable: no ui/ changes in this slice |
| Windows compile (P2) | GitHub Actions `build-windows` run **44394145315** on this branch: **success**, all steps green (details in the P2 section) |

## Live suite transcript (run 4, excerpts; full log
~/workspace/.tmp-build/phase3-assets/suite-run4.log)

```
PASS: test1  (approve-once)          PASS: test2  (deny)
PASS: test3  (approve --always)      PASS: test5-pause
PASS: test5-files                    PASS: test7  (proc)
PASS: test8  (mcp echo)              PASS: test4  (approval timeout)
PASS: test6-pairing                  PASS: test6c-replace
PASS: test6b (device TOFU)           PASS: testE2a
PASS: testE2b                        PASS: testE3
PASS: testE4                         PASS: testF1
PASS: testF2                         PASS: testF3
PASS: testE6 (no secrets in audit)
----- TEST P1 -----
pair G exit: 0
uia exit: 1 err: error: gui not supported on this platform
shot exit: 1 err: error: gui not supported on this platform
PASS: testP1-uia / testP1-shot / testP1-alive (state exit 0 after)
----- TEST P3-never -----
never uia exit: 1 err: error: refused: Gui is set to Never on this PC
never shot exit: 1 err: error: refused: Gui is set to Never on this PC
audit Never lines: 2, gui_error lines: 0 (expect 0)
PASS: testP3-never-uia / testP3-never-shot
----- TEST P3-ask -----
approval id: appr-1795034216518-7431-0 capability=gui lines: 1
shot exit: 1 err: error: gui not supported on this platform
audit order: approval_approved line 8 < gui_error line 9
PASS: testP3-ask
----- TEST P3-unsigned -----
RECV {"type":"error","id":"p3u1","message":"refused: unsigned request"}
PASS: testP3-unsigned   (audit: sig_refused ... type=screenshot)
----- TEST P4 -----
base64-blob flag: 0, content-marker flag: 0, pairing.json shape ok: yes
PASS: testP4
----- TEST P5 -----
help exit: 0 (usage lists uia and shot; P1 stderr has no panic/backtrace)
PASS: testP5
================ SUMMARY: PASS=28 FAIL=0 ================
```

## Criteria mapping

- **P1 PASS** — offline copy build exit 0 (above); baseline
  suite 19/19 inside the 28-test run; new Linux behavior proven
  by testP1-uia/testP1-shot (keyed client, gui tier Allow: both
  requests return the clean `gui not supported on this
  platform` error, exit 1, no panic) and testP1-alive (device
  answers `state` afterwards, exit 0).
- **P2 PASS (branch run; the spec's merged-master run happens
  post-merge by push trigger)** — GitHub Actions
  `build-windows` run **44394145315** (workflow_dispatch on
  agent/20261118-muse-pc-phase3, head ba2b341): conclusion
  **success** in 15m55s. Steps: checkout, toolchain, node,
  Install UI deps, **Build workspace (compile gate) — the step
  that compiles link-core's gui module for Windows — green**,
  Bundle app (release + NSIS installer) green, both artifact
  uploads green. Two earlier runs are the iteration record:
  44392981851 failed the compile gate with 6 errors
  (E0271/E0277: `CreateCompatibleDC` and `BitBlt` take a
  concrete `HDC` in windows 0.58, not `Option<HDC>`; the
  `GetDC`/`ReleaseDC` Option forms compiled as written), fixed
  in 2392e88 + ba2b341 (the split into two commits is a race
  artifact: the first commit's `git add` ran before the second
  edit landed; the follow-up carries it, both are in the
  branch). Run 44393950835 was cancelled by me once the race
  was spotted, before it could burn a full cycle on the
  half-fixed tree. The run's uploaded Cargo.lock is
  byte-identical to the committed lock modulo CRLF line
  endings (md5 after CR stripping: identical), so CI compiled
  exactly the committed resolution.
- **P3 PASS** — testP3-never-uia/shot (tier Never: refused
  before execution, `refused: Gui is set to Never on this PC`,
  refusal audited, zero gui_error lines, i.e. the platform code
  never ran); testP3-ask (tier Ask: request held with
  capability=gui, signed approve released it, platform error
  returned AFTER approval; audit line order proves the gate
  order); testP3-unsigned (pin exists: plain unsigned
  screenshot refused `refused: unsigned request`, audited
  `sig_refused ... type=screenshot`).
- **P4 PASS** — testP4 greps over the P1/P3 stacks' audit logs:
  no base64-shaped blob (>=100 chars of the base64 alphabet),
  no `png_b64`/`screenshot_data`/`"name":` content markers;
  pairing.json shape unchanged ({code, link_id}); relay state
  shape re-verified by testF3 (exactly device_pubkey, paired,
  client_pubkey, pairing_completed_pending; no secrets).
- **P5 PASS** — testP5 + P1 runs: `muse-link uia` and
  `muse-link shot` exit 1 with the platform error on stderr and
  no panic/backtrace text; `muse-link --help` exits 0 and its
  usage lists `uia` and `shot`.
- **P6 NOT DONE (deferred by spec)** — on-PC proof requires
  DAREK225 powered on: a snapshot of a real window returning
  its actual tree and a screenshot PNG that opens showing the
  desktop. Not run in this round; the Windows code is only
  compile-verified (P2), never executed.

## Harness bugs found and fixed during the runs (honesty record)

- **Run 1 lost**: the suite, its helpers, and its log lived in
  /tmp; the VM recycled mid-run and wiped all three (the run's
  own result never landed). Assets moved to
  ~/workspace/.tmp-build/phase3-assets (persistent), the log
  with them, and every CLI call gained a hard `timeout 20` in
  run_link so a stalled stack fails a test instead of hanging
  the suite.
- **Run 2 (PASS=7 FAIL=21, invalid)**: `pair()` assigned
  `local name=$1 port=$(cat $SROOT/$name/port) code=$(...)` in
  ONE local statement; bash expands all arguments before the
  builtin runs, so $name was the outer (unbound) value, the
  port came out empty and every keyed pairing failed with
  connection resets. Raw-client tests (which read the code
  directly) passed, which localized it. Fixed by splitting the
  assignments; run 3 then scored 23/28.
- **Run 3 residual (E2b/E3/E4/P3-ask/P3-unsigned)**: stacks E
  and I lost a startup race — the agent's first connect beat
  the relay's bind, failed, and waited out the 2s reconnect
  backoff while the harness fired pair(). The relay accepts a
  coded client hello when it has no expected code yet
  ("pre-device queueing" back-compat) WITHOUT pairing it; the
  client's queued signed request then reaches a device with
  no client pin and is refused `bad signature`, and the link
  is left unpaired for every later client. Harness fix:
  start_stack now waits for the agent's `Connected` event
  before returning. Run 4: 28/28.
  **Baseline quirk worth the parent's attention** (pre-existing,
  not introduced by this slice): a client that connects in the
  window between relay start and the device's first hello is
  welcomed but never paired, and its signed requests are
  refused by the pin-less device with no path to recovery
  short of reconnecting after the device is up. Real-world
  impact is small (the product relay is long-lived and the
  device connects first), but the relay's accept-without-pair
  branch is the root of it.

## NOT DONE (honest list)

- P6 on-PC proof (deferred by spec, above).
- The Windows gui module has never executed anywhere: CI is a
  compile gate only. First on-PC run may surface runtime issues
  (UIA permissions, session isolation) that compilation cannot.
- Screenshot capture uses GDI BitBlt per spec; windows that
  resist GDI capture (some GPU/DirectX surfaces) can come back
  black. DXGI is a later slice by design.

## P6 ADDENDUM (2026-11-18, parent-run on DAREK225)

P6 was deferred until the PC was on. Executed 2026-11-18 ~17:43 EST
against the installed master build (928c33e; app + race-fixed relay),
client = CI muse-link.exe, key C:\Users\darek\client-win.key (pin
fp f102347224852c8a, re-pinned on reconnect per audit).

- UIA: `muse-link uia` held for approval
  (appr-1795041792154-18912-0, capability=gui detail=uia_snapshot),
  `approve` sent approve_once, device audit
  `uia_snapshot nodes=308 truncated=false`, client stdout 60,084
  bytes of tree JSON. The tree contains the chat pane itself
  (Intermediate D3D Window at [324,253,656,590] with an
  EmbeddedBrowserTabRootView child).
- Screenshot: `muse-link shot p6-shot.png` held for approval
  (capability=gui detail=screenshot), approved once, device audit
  `screenshot width=1280 height=720 bytes=1320235`; file magic
  137 80 78 71 (PNG); image visually verified by the parent (real
  desktop, Muse PC window, muse.ai sign-in page in the pane).

P6: PASS. Phase 3 is complete: P1-P6 all verified.
