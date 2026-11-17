# Muse PC: seeing and playtesting (subsystem design)

Status: v0.1, 2026-11-16. Companion to DESIGN.md. Answers Darek's
question directly: how does Muse actually *see* a game and *play* it,
accurately, through the PC app? Primary target: his UE5 voxel game.
Works for any windowed game; web games go through the browser path.

## 1. The one hard constraint, and the three modes it forces

A vision loop (capture frame → send to agent → decide → send input)
takes roughly 1-3 seconds per cycle. No design makes that
human-reaction-speed, so the subsystem splits play into three modes
and is honest about which is which:

1. **Scripted playtests (the workhorse).** Bots and scenario scripts
   run *on the PC at full speed*: navigation-mesh movement, input
   sequences, engine calls. The agent designs the test, launches it,
   and judges the evidence. This is where most playtest value is:
   repeatable, assertable, tireless.
2. **Agent-driven play (deliberate).** The agent plays directly
   through the vision loop at low frequency: menus, inventory,
   dialogue, slow exploration, checking that a flow works end to end.
   Fine at 1-3s per decision; useless for combat timing, and the
   design never pretends otherwise.
3. **Watch mode.** The agent observes a human or a bot playing, via
   sampled frames plus telemetry, and flags defects live with
   timestamps ("resources overlapping at the north city, 04:12").
   This is the mode that would have caught the Frontier complaints
   (recycled look, overlapping resources, broken biomes) as evidence
   instead of vibes.

## 2. Seeing: capture paths, in preference order

Same stack discipline as the rest of the app: best channel first.

1. **In-engine capture (games that allow it, UE5 first).** The game
   renders the exact frame itself: UE screenshot requests and
   SceneCapture render targets, taken at scripted moments (arrived at
   checkpoint, opened menu, took damage). No window chrome, no
   occlusion, exact resolution, can capture off-screen angles a
   player never sees (top-down biome check). Highest quality evidence.
2. **Per-window capture (any app).** Windows.Graphics.Capture grabs
   one window's surface even if it is behind other windows. This is
   the default for generic games and apps.
3. **Desktop capture (fallback).** DXGI Desktop Duplication for the
   full screen, for exclusive-fullscreen titles and desktop-level
   verification.

Sampling strategy, because raw video to an agent is waste:
- **Checkpoint frames:** full-res stills at scenario-defined moments.
- **Event frames:** on telemetry triggers (death, error, fps drop,
  new area), the app grabs a frame automatically.
- **Play stream:** during agent-driven play only, an adaptive
  2-8 fps downscaled stream; rate rises when the scene is changing,
  drops when it is static. Stops the moment the task ends (resource
  budget, DESIGN.md section 3).

Every frame is paired with telemetry at the same timestamp: game log
lines, fps/frametime, player position, game state from the engine
bridge. A screenshot with coordinates and a log context is evidence;
a bare screenshot is a picture.

## 3. Playing: input paths, in preference order

1. **Engine-native control (UE5).** No fake input at all:
   - **Remote Control API** (HTTP/WebSocket, editor and packaged
     builds with `-RCWebControlEnable`): call functions, set
     properties, spawn actors, drive game state directly.
   - **Python remote execution** (built into UE 5.4+, no plugin):
     run arbitrary Python inside the running editor or game.
   - **Console commands and debug/cheat functions:** teleport, spawn,
     god mode, time dilation — set up any test state in one call.
   - **Automation Driver:** structured interaction with UMG menus by
     widget identity (the in-game equivalent of the UIA channel),
     plus Epic's Automation Specs and Gauntlet for headless
     regression and soak playtests.
2. **Scripted local bots.** Scenario scripts (section 4) executed by
   the app: NavMesh-driven movement (the game's own AI controller
   walks the character), timed input sequences, state assertions.
   Full game speed, zero agent latency in the loop.
3. **OS input.** SendInput keyboard/mouse for any game or app.
   Covers nearly everything that accepts normal Windows input.
4. **Virtual gamepad (optional module).** For gamepad-first titles, a
   virtual Xbox 360 pad the game cannot distinguish from hardware.
   Verified state of the art, stated plainly: ViGEmBus is *archived*
   (final v1.22.0, 2023) but production-signed, still working, and
   widely tolerated; its successor VirtualPad is commercial, and
   open-source VIIPER is the emerging path (DS4Windows 5 uses it).
   Design: pin ViGEmBus 1.22.0 behind the module interface, swap to
   VIIPER when it matures. Caveat for the public product: synthetic
   input and anti-cheat titles do not mix; playtesting your own
   builds is unaffected, and the module is off by default.

## 4. Scenarios: what a playtest actually is

A scenario is a file the agent writes and the app runs. Example,
voxel game:

```json
{
  "game": "voxel-survival",
  "build": "latest packaged",
  "steps": [
    {"do": "launch", "args": "-windowed -resx=1280 -resy=720"},
    {"do": "console", "cmd": "Teleport -1200 4500 300"},
    {"do": "bot.walk_route", "waypoints": [[-1200,4500],[300,5200],[2600,4800]]},
    {"do": "capture", "name": "river-crossing", "mode": "in-engine"},
    {"do": "assert", "check": "player.z > water_level - 50",
     "fail_msg": "player fell through terrain at river crossing"},
    {"do": "assert", "check": "fps.p5 > 45", "window_s": 30},
    {"do": "bot.wait", "s": 20, "note": "watch vegetation growth tick"},
    {"do": "capture", "name": "plains-biome-topdown", "camera": "topdown"}
  ]
}
```

Assertions are what separate a playtest from a screenshot tour:
position and state checks from the engine bridge, fps floors from
telemetry, crash and error scanning from the game log, plus the
agent's visual judgment on the captured frames (missing textures,
overlapping UI, wrong biome placement, recycled-looking assets).

## 5. The playtest report

Every run produces a report Darek can skim in a minute:
- Verdict per scenario step: pass/fail with the evidence frame inline.
- Defect list: each with timestamp, world coordinates, frame, and the
  log lines around it.
- Performance summary: fps distribution, worst frametimes, memory,
  from UE Insights traces when enabled.
- A recorded clip of the run (the app's capture ring buffer, saved
  on failure or on request), so he can watch what the bot did instead
  of trusting the summary.

## 6. UE5 bridge checklist (voxel game, concrete)

To make a UE5 project fully playtestable by Muse, the project needs:
- Plugins enabled: Remote Control API, Automation Driver, Python
  Editor Scripting. (Epic ships all three; no third-party code.)
- Packaged builds launched with `-RCWebControlEnable` for test
  builds only, never in a public release build.
- A tiny project-side test hook (one Blueprint function library or
  C++ cheat manager extension): expose game state the assertions
  need (player position, water level, biome at location, entity
  counts). Half a day of work, once, and every future playtest gets
  real assertions instead of guesses.
- Optional: Pixel Streaming for the one case the frame sampler is
  not enough — Darek watching a live session remotely, or a human
  playing while the agent watches the same stream.

Version note from the 2026-11-16 check: Epic's own MCP for the
editor is experimental and UE 5.8+ only; the design does not depend
on it. Remote Control + Python remote execution cover 5.4+ today,
and community UE MCP servers exist if a project wants them (the app
hosts MCP servers anyway, DESIGN.md section 4).

## 7. Generic games and web games

- **Any windowed game:** per-window capture + SendInput + scripted
  input bots. No engine bridge means no state assertions; evidence
  is frames plus log files where the game writes them.
- **Web games (Frontier):** the browser is the engine bridge —
  the Chrome extension already gives view + click + keys today, and
  the app adds scripted scenarios over CDP with canvas frame
  capture. Frontier's improvement plan can be playtested this way
  before the app even ships.

## 8. Where it lands in the build plan

- Phase 1-2: unchanged (link core, chat, approvals).
- Phase 3 gains this subsystem explicitly: capture service (all
  three paths), OS input, UE5 bridge (Remote Control, Automation
  Driver, Python remote exec), scenario runner v1, report generator.
  Virtual gamepad module last in the phase, behind its own switch.
- The voxel game becomes the subsystem's first real customer: its
  terrain, water, and biome rules are exactly what scripted
  playtests with assertions are for.

## 9. Limits, stated once

- No human-speed reactive play from the vision loop. Combat-timing
  judgment runs through local bots and telemetry, not the agent's
  reflexes.
- Visual judgment catches what a frame shows: layout, overlap,
  missing or wrong assets, broken terrain. It does not catch game
  feel, difficulty fairness, or fun. Those stay Darek's calls, made
  faster because the evidence is gathered for him.
- Anti-cheat-protected third-party games are out of scope for
  synthetic input, by design.
