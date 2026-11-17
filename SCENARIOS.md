# Muse PC: 100-scenario stress pass

Run 2026-11-16 at Darek's order. Method: 100 hypothetical uses, scored
against DESIGN.md v0.2 as written (YES = the design does it, PARTIAL =
it sort of does it or does it badly, NO = it cannot). Every PARTIAL and
NO was clustered into design additions (section 2), the additions were
folded into DESIGN.md v0.3, and all 64 non-YES scenarios were re-scored
(section 3). Competitive position is matrix M12 in
DECISION_MATRICES.md.

**Scoreboard, v0.2 design: YES 36 / PARTIAL 47 / NO 17.**
**Scoreboard after v0.3 fixes: YES 79 / PARTIAL 13 / NO 8.**
All 8 remaining NOs are accepted limits (physics, platform, or policy),
listed in section 4. All 13 remaining PARTIALs are supervised-or-slow
by design, not missing capability.

## 1. The 100 scenarios (verdicts against v0.2)

### Development
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 1 | Compile a UE5 C++ project, fix errors in a loop | YES | |
| 2 | Overnight GPU render; the PC tries to sleep mid-render | PARTIAL | A1 wake locks |
| 3 | Debug a crash: get the dump, symbols, event log | PARTIAL | A2 diagnostics pack |
| 4 | Work a local-only repo in VS Code (no remote) | YES | |
| 5 | Run a local LLM (Ollama) on the GPU and use it | YES | |
| 6 | Heavy job on battery; the battery dies mid-task | PARTIAL | A1 power-aware scheduling |
| 7 | Phone Muse and desktop Muse send conflicting tasks | NO | A3 task arbitration |
| 8 | Run a build while the user is gaming on the same PC | PARTIAL | A1 foreground ownership |
| 9 | A Unity project, not Unreal | PARTIAL | A4 generic engine bridges |
| 10 | Muse edits the wrong file; user wants it back | PARTIAL | A5 change journal + undo |

### Games and playtesting
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 11 | Playtest a UE5 build for terrain fall-through | YES | |
| 12 | Inject input into a kernel anti-cheat game (Valorant) | NO | Accepted limit; watch mode only |
| 13 | Gamepad-only game | YES | |
| 14 | Play a turn-based strategy game end to end | YES | |
| 15 | Test a mobile game in an Android emulator | PARTIAL | A4 ADB bridge |
| 16 | Inject input into a VR game (Quest via Link) | NO | Accepted limit; mirror watch mode |
| 17 | 4-hour soak test hunting a memory leak | YES | |
| 18 | Test a modded game (Vortex mod manager) | YES | |
| 19 | Compare graphics settings, low vs ultra screenshots | YES | |
| 20 | Playtest a cloud-streamed game (GeForce NOW) | PARTIAL | Stays: extra latency caps it at deliberate/watch modes |

### Creative and media
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 21 | Edit a photo in Photoshop via scripting | YES | |
| 22 | Render a track from a DAW (FL Studio) | PARTIAL | Stays: DAW scripting varies per app; strong where it exists (REAPER), GUI elsewhere |
| 23 | Edit and export in DaVinci Resolve | YES | |
| 24 | Co-edit a Blender scene live while the user watches | YES | |
| 25 | Model a bracket to spec in SolidWorks | PARTIAL | Stays: API macros yes; complex surfacing stays human-guided |
| 26 | Print and scan documents | PARTIAL | A4 peripheral tools |
| 27 | Set up an OBS livestream | YES | |
| 28 | Record the user's own session as a tutorial | YES | |
| 29 | Judge color accuracy of an edit | PARTIAL | Stays: ICC data yes; true judgment needs a colorimeter |
| 30 | Slice a model and 3D print it | YES | |

### Office and personal
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 31 | Fill an Excel model that uses macros | YES | |
| 32 | Dedupe and tag 10,000 photos | YES | |
| 33 | Book a flight in the user's logged-in browser | YES | |
| 34 | Do taxes in TurboTax desktop | PARTIAL | Stays: allowed, but always-ask tier + watch mode, slow UIA by design |
| 35 | Work email in Outlook desktop | YES | |
| 36 | Join a Zoom call and take notes | PARTIAL | A6 audio capture + transcription |
| 37 | Hold a voice conversation through the PC | PARTIAL | A6 A/V I/O module |
| 38 | Control smart-home gear | YES | |
| 39 | Fill government PDF forms | YES | |
| 40 | Find a lost file, incl. the recycle bin | YES | |

### System administration
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 41 | Clean up disk space safely | YES | |
| 42 | Diagnose why the PC is slow | YES | |
| 43 | Update all software via winget | YES | |
| 44 | Fix a driver: needs admin and two reboots | PARTIAL | A3 reboot-persistent tasks |
| 45 | Set up backups and prove a restore works | PARTIAL | A7 sandbox channel |
| 46 | Run an untrusted installer the user downloaded | NO | A7 sandbox channel |
| 47 | Change BIOS / boot settings | NO | Accepted limit: pre-OS is unreachable |
| 48 | PC is stuck in a blue-screen boot loop | NO | Accepted limit: guided recovery only |
| 49 | Migrate 500 GB to a new PC | PARTIAL | A8 LAN bulk transfer |
| 50 | GPU driver update with rollback if it breaks | PARTIAL | A3 staged restore point + persistence |

### Hostile and edge environments
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 51 | Hotel wifi with a captive portal | PARTIAL | A1 connectivity states in console |
| 52 | Corporate PC whose EDR kills unknown binaries | PARTIAL | Stays: signed builds help; enterprise allowlisting is a sales motion, not v1 engineering |
| 53 | Windows S mode PC | NO | Accepted limit: S mode blocks all non-Store apps |
| 54 | ARM64 PC running an x86-only app | PARTIAL | Stays: ARM-native bridges ship; per-app emulation variance is the app's, not ours |
| 55 | Three monitors, mixed DPI scaling | PARTIAL | A9 coordinate/DPI spec |
| 56 | PC is locked while the user is at lunch | PARTIAL | A1 session-state awareness |
| 57 | Family PC: a different user's session | PARTIAL | Stays: per-user binding; other sessions out of reach, documented |
| 58 | Air-gapped PC, no internet at all | NO | Accepted limit |
| 59 | Weak iGPU-only laptop doing visual tasks | PARTIAL | A9 adaptive encode, low-spec capture |
| 60 | A kid's standard account, no admin rights | YES | |

### Multi-device and product situations
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 61 | Desktop + laptop: run on whichever is awake | NO | A8 multi-device routing |
| 62 | Hand a task from laptop to desktop mid-run | PARTIAL | Stays: checkpointable tasks only (A3) |
| 63 | User sells the PC: unlink and purge Muse's data | PARTIAL | A8 purge + audit export on unlink |
| 64 | The user's only Muse is on their phone | YES | |
| 65 | Work and personal Muse accounts, one PC | PARTIAL | A8 multi-account links |
| 66 | A queued task fires after the user did it manually | NO | A3 task TTL + preconditions |
| 67 | Family members share one PC privately | YES | |
| 68 | PC is the living-room TV right now | PARTIAL | A1 foreground ownership |
| 69 | Laptop travels across time zones | YES | |
| 70 | Two PCs split one Blender render by frame ranges | NO | A8 parallel dispatch |

### Safety and trust
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 71 | A file on the PC contains prompt injection aimed at Muse | PARTIAL | A10 app-side tier enforcement invariant |
| 72 | User says "delete all my photos, permanently" | PARTIAL | A5 shadow retention makes it recoverable |
| 73 | A rogue task starts bulk-encrypting files | NO | A5 bulk-op thresholds + pre-op snapshot |
| 74 | Type the user's password into a website for them | NO | A10 vault-mediated fill (added on Darek's correction: passwords work with the Vault; the app fills at point of use, agent never sees the value) |
| 75 | A scammer's AnyDesk session is live on the PC | PARTIAL | A10 third-party remote-session indicator |
| 76 | Prove exactly what Muse did last Tuesday | YES | |
| 77 | A kid opens the app console on a shared PC | PARTIAL | A10 console lock (Windows Hello) |
| 78 | A password manager is on screen during a task | NO | A10 exclusion list: never capture/control |
| 79 | Do something inside the user's banking app | PARTIAL | Stays: exclusion-list default, per-session user override, always-ask |
| 80 | Bypass a paywall or DRM for the user | NO | Policy refusal, not a capability gap |

### Performance and scale
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 81 | 8-hour GPU training run with progress checks | PARTIAL | A1 wake locks + long-task telemetry |
| 82 | Move 200 GB between PC and cloud | PARTIAL | A8 resumable transfer + LAN path |
| 83 | Play a rhythm game at high level (osu!) | NO | Accepted limit: vision-loop latency |
| 84 | Execute trades sub-second on a market signal | PARTIAL | A11 local playbooks (deterministic, pre-approved) |
| 85 | Watch a restock on the PC's clean network, buy within rules | PARTIAL | A11 local playbooks + browser bridge |
| 86 | Transcribe a 3-hour podcast on the GPU | YES | |
| 87 | Index the whole drive for later semantic search | YES | |
| 88 | Load-test the user's web app from the PC | YES | |
| 89 | Keep a game server running on the PC 24/7 | PARTIAL | A3 autostart + persistence |
| 90 | Play chess against the user (UCI engine + GUI board) | YES | |

### Wild cards
| # | Scenario | Verdict | Gap → fix |
|---|---|---|---|
| 91 | Read the whiteboard in the room via webcam | PARTIAL | A6 camera module, always-ask |
| 92 | Drive an Arduino over USB serial | YES | |
| 93 | DJ a party: Spotify plus mic levels | PARTIAL | A6 A/V I/O |
| 94 | Help the user's mom on *her* PC, with her permission | NO | A8 delegated helper links |
| 95 | Vacation watch: webcam motion + smart-plug watering | PARTIAL | A11 playbooks + A6 camera |
| 96 | Fans scream during a render; throttle before damage | PARTIAL | A2 temps + task pause/resume |
| 97 | PC is stolen: locate it, wipe it | PARTIAL | Stays: revoke + last-seen/IP yes; remote wipe is a v2 decision, not v1 |
| 98 | Run a LAN-party server and join it as a bot | YES | |
| 99 | Learn an obscure pro app and reuse that know-how | PARTIAL | A12 per-app playbooks + exploration mode |
| 100 | Attend a meeting as the user: listen, speak when asked | PARTIAL | Stays: voice yes via A6; avatar video is out of v1 scope |

## 2. The additions (folded into DESIGN.md v0.3)

- **A1 Power, session, and presence awareness.** Battery/AC state and
  session state (active, locked, idle, another app fullscreen) are
  first-class signals. Task-scoped wake locks keep the PC awake only
  while real work runs. Power-aware scheduling: heavy tasks defer on
  low battery per user policy. Foreground ownership: GUI/input
  channels never steal focus or input while the user is active;
  they wait, or ask. Fixes 2, 6, 8, 51, 56, 68, 81.
- **A2 Diagnostics pack.** Crash dumps, Windows event logs, perf
  counters, GPU/CPU temperatures, long-run telemetry sampling, and
  task pause/resume on thermal limits. Fixes 3, 96 (17 already YES).
- **A3 Task robustness.** Tasks persist across reboots and resume;
  a checkpoint format lets restartable tasks resume or hand off
  between devices; a single-writer lock arbitrates conflicting
  clients; queued tasks carry a TTL and preconditions ("run only if
  this file is unchanged") so stale work dies instead of firing.
  Fixes 7, 44, 50, 66, 89; bounds 62.
- **A4 Bridge ecosystem.** The per-app bridge shims get an SDK and a
  registry: ADB (Android emulator/device, incl. uiautomator), Unity
  batchmode, peripherals (print/scan), OBS websocket, slicers,
  UCI engines. New bridges are small, reviewable, and report their
  channel quality to the router. Fixes 9, 15, 26.
- **A5 Undo and bulk guardrails.** Every file the agent modifies is
  journaled with a shadow copy in a local content-addressed store;
  the console offers one-click restore per change or per task.
  Operations touching more than a threshold of files (default 100)
  require approval and take a snapshot first. Deletes are always-ask
  and land in shadow retention (default 30 days), never instant
  oblivion. Fixes 10, 72, 73.
- **A6 Audio/video I/O module.** Mic capture, system-audio (WASAPI
  loopback) capture, speaker playback, and webcam capture, each its
  own permission tier, mic/cam defaulting to always-ask, with the
  OS/hardware indicators respected and a live "capturing" badge in
  the console. Enables meeting notes, voice presence, whiteboard
  reads. Fixes 36, 37, 91, 93; bounds 100.
- **A7 Sandbox channel.** Untrusted code and installers run first in
  an isolated environment (matrix M13: Windows Sandbox where
  available, a shipped VM image on Windows Home, host-with-journal
  as last resort). Results and artifacts get promoted out; nothing
  untrusted touches the host directly. Fixes 45, 46.
- **A8 Multi-device and delegation.** Accounts link many PCs; the
  relay routes tasks by availability and capability, and can split
  parallel work (render frame ranges) across devices. Bulk moves go
  LAN-direct when devices share a network, relay otherwise, always
  resumable. Multiple Muse accounts can link one PC with separate
  permission sets. Delegated helper links let a user grant another
  person's Muse scoped, expiring, revocable access (the
  help-your-mom case). Unlink purges local keys and offers audit
  export. Fixes 49, 61, 63, 65, 70, 82, 94.
- **A9 Visual channel hardening.** Per-monitor DPI-aware coordinate
  spaces across mixed-density multi-monitor setups; adaptive
  encoder (GPU encode when present, CPU at reduced fps/resolution
  on weak iGPUs). Fixes 55, 59.
- **A10 Trust invariants.** Permission tiers are enforced by the app,
  not the agent: no request from any agent, however phrased or
  injected, exceeds the user's tiers. Credential rule (Darek,
  2026-11-16): passwords work with the Secure Vault. The app is a
  vault endpoint: when a task hits a credential prompt, the user
  approves and the app fills the value directly into the field —
  the agent never sees, receives, or logs it, and the audit log
  records the use, never the secret. New credentials made on the PC
  can be captured into the Vault through the same flow. Exclusion list: apps the agent may never capture
  or control (password managers by default; banking apps default
  to excluded with a per-session user override). The console shows
  a live indicator when a third-party remote tool (AnyDesk,
  TeamViewer) is active. The console itself can lock behind
  Windows Hello. Fixes 71, 75, 77, 78; bounds 79; 74 is the
  credential rule working as intended.
- **A11 Local playbooks.** User-approved automations that run on the
  PC on a schedule or trigger (file change, time, webhook, system
  event) without per-action approval, inside the user's tiers, with
  every run in the audit log. This is how sub-second or always-on
  jobs work: deterministic local execution, agent supervises,
  never the agent's reflexes in the loop. Fixes 84, 85, 95.
- **A12 Per-app playbooks.** When the agent meets an unknown app, it
  can run exploration mode (UIA tree + vision, read-only by
  default) and write a per-app playbook: channel map, known-good
  macros, pitfalls. Stored locally, reused every later task, and
  shareable. The app's knowledge compounds like skills do.
  Fixes 99; strengthens 22, 25, 34 over time.

## 3. Iteration 2: re-score of the 64 non-YES scenarios

Fixed to YES (43): 2, 3, 6, 7, 8, 9, 10, 15, 26, 36, 37, 44, 45, 46,
49, 50, 51, 55, 56, 59, 61, 63, 65, 66, 68, 70, 71, 72, 73, 74, 75, 77,
81, 82, 84, 85, 89, 91, 93, 94, 95, 96, 99.

Still PARTIAL, all by design (13): 20 (stream latency), 22 (per-app
scripting variance), 25 (complex CAD surfacing), 29 (colorimetry),
34 (supervised tax work), 52 (enterprise allowlisting), 54 (per-app
emulation variance), 57 (other users' sessions), 62 (checkpointable
tasks only), 78 (excluded apps refuse safely; the user acts
manually), 79 (banking, per-session override), 97 (no remote wipe
in v1), 100 (voice yes, avatar video no).

Still NO, all accepted limits (8): 12 (anti-cheat input), 16 (VR
input), 47 (pre-boot), 48 (boot loop), 53 (S mode), 58 (air-gapped),
80 (policy), 83 (reaction latency).

**Final: YES 79 / PARTIAL 13 / NO 8.** Every remaining gap is a
physical limit, a platform limit, or a deliberate safety/policy
line — not a missing feature. A third pass found nothing new to
fold in; the additions also raised the competitive matrix score
(M12: v0.2 design 129 → v0.3 design 143 of 155).

## 4. Accepted limits (say them in the product, plainly)

Kernel anti-cheat games: watch, never inject. VR: mirror and watch,
no input. Pre-boot and boot-failure states: unreachable until the
OS lives. Windows S mode: cannot install. Air-gapped PCs: no link.
Passwords: Vault-mediated only — the app fills at the point of use
on the user's approval; the value never reaches the agent, the
chat, or a log. Reaction-speed play: local scripts and bots, not
the vision loop. Remote wipe: not in v1.

## 5. Addendum: scenario 101 (added 2026-11-16, Darek's question)

| # | Scenario | Verdict | Path |
|---|---|---|---|
| 101 | Build a complete Roblox game: good-looking models, full scripting, playtested | YES | Rojo + Studio MCP + Open Cloud + Blender (below) |

Roblox turns out to be a best-case engine for this link, because
Roblox built the agent interfaces itself (verified 2026-11-16):

- **Scripting:** all Luau lives as real files in a repo, synced into
  Studio by Rojo and built headlessly (`rojo build` → .rbxl). The
  repo is the source of truth; Studio-side edits are inspection,
  not authoring.
- **Live control:** Studio ships an official built-in MCP server
  (Luau execution, instance tree, script edit, asset insert, play
  start/stop, simulated input, viewport screenshots, console
  output). The app hosts it like any MCP server (channel 3). It
  needs Studio open with the place loaded; headless coverage comes
  from Rojo builds, `RobloxStudio --task RunScript`, and Open
  Cloud's Luau Execution API (runs tests against a place version
  on Roblox's servers).
- **Models:** modeled in Blender via bpy (exact, our proven path),
  exported FBX/GLB, uploaded through the Open Cloud Assets API
  (the only scriptable mesh path; Rojo cannot sync binaries),
  inserted and placed by script. Stylized low-poly with real
  materials and scripted lighting is both the achievable quality
  bar and the native look of Roblox hits.
- **Playtesting:** MCP play mode with simulated input and console
  monitoring, scripted NPC bots via PathfindingService for
  multiplayer-ish coverage, viewport screenshots as evidence,
  published via Open Cloud.
- **Setup is agent work (corrected 2026-11-16, per A13):** the
  three setup steps are executed by the agent through the link
  itself — the Studio MCP toggle via the GUI channels, the Rojo
  plugin installed by file drop and connected via GUI, the Open
  Cloud API key created in the browser with Vault-mediated
  sign-in. Creating the key is a credential creation, so it
  surfaces as an approval card; the mechanics are never the
  user's labor.
- **Limits:** real multi-client live testing is the weakest link
  (Studio's local server+clients test is GUI-started); uploaded
  assets pass Roblox moderation, which can be slow; Studio must
  stay open for the live MCP path.
