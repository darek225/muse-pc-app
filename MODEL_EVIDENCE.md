# MODEL_EVIDENCE — Blender modelling driver slice (2026-11-20)

Branch: `agent/20261120-blender-model` off master `b133a4f`.
Code commit: `54dbf12` "Add Blender modelling driver + chess queen
example" (jobs/blender_model.py, jobs/examples/chess_queen.py,
jobs/README.md; 791 insertions, no existing files touched).
Verification below is the coordinator's independent re-run, not
the worker's report alone.

## Criterion 1 — happy path on VM Blender 4.2.3: PASS

Command (coordinator's own run, fresh output dir):

    TMPDIR=/home/hatch/workspace/.tmp-build python3 jobs/blender_model.py <params.json>

params: blender=/home/hatch/.local/blender-test/blender-4.2.3-linux-x64/blender,
build_script=jobs/examples/chess_queen.py, output_blend/output_dir
in scratch, samples=48, preview_max_width=640.

- Exit code 0.
- queen.blend saved, 1,462,232 bytes (byte-identical size to the
  worker's run; deterministic build).
- 4 angle PNGs written, all 640x544.
- Checkpoint final state: stage="complete", progress_pct=100.0,
  failed_stage=null, error=null, previews lists all 4 PNGs,
  angle_timings_s present (below). Intermediate checkpoints were
  written after build / save / stage / each angle render.
- JOBPROGRESS: 15 lines, pcts verified monotonic non-decreasing
  (0 -> 5 build -> 30 built -> 40 saved -> 45 staged -> 58.8 /
  72.5 / 86.2 per-angle -> 100 complete).

Render times per angle (Cycles CPU, 48 samples, 640x544):

| angle | worker run | coordinator run |
|---|---|---|
| front | 41.0s | 26.3s |
| three_quarter | 42.9s | 26.8s |
| side | 33.9s | 25.1s |
| top | 42.8s | 24.0s |

(Variance is VM CPU contention; both runs completed all stages.)

## Criterion 2 — previews visually verified: PASS

The coordinator read all four PNGs as images from its own run:

- front.png: recognizably a chess queen — ivory lathe body with
  flared base and stem, gold collar band, crown of gold balls
  around a larger center orb; framed with margin, lit, mid-grey
  studio backdrop.
- three_quarter.png: same subject at an angle; crown ring and
  collar read with depth.
- side.png: profile view, consistent with the lathe construction.
- top.png: looking down on the crown — 8 gold balls in a ring
  around the center orb, gold collar ring visible below the head,
  circular base.

No grey-cube failure, no missing-material pink, no empty frames
in any angle. Cosmetic nit (not a failure): the crown spikes are
mostly hidden inside the crown balls; the coronet reads as balls
on the rim, which is a legitimate queen silhouette.

## Criterion 3 — honest failure: PASS

Coordinator's own run with a build script that raises
RuntimeError("boom"):

- Driver exit code 1 (stage script exits via os._exit(3) after
  writing the checkpoint; the driver propagates failure).
- Checkpoint: stage="failed", failed_stage="build",
  error="RuntimeError: boom", progress_pct=5.0.
- Full traceback present in driver stdout (recoverable via
  proc_tail semantics), plus a JOBPROGRESS failure line.
- Worker additionally verified the missing-blender-binary case:
  exit 1, the outer driver writes the failure checkpoint itself
  (failed_stage="launch").

## Criterion 4 — repo hygiene: PASS

git status in the worktree before commit showed only the three
new paths; no crates, no render driver, no existing files
modified. After this evidence commit the tree is clean.

## Criterion 5 — this file maps criteria to outputs: PASS

## Deviation found and fixed during the build

The spec's framing formula applied radians() to camera.data.angle,
but that property is already in radians; the first run framed the
queen as a speck ~60x too far away. The driver now uses the radian
angle directly and frames on the smaller of the horizontal /
vertical FOV. Worth correcting in the spec text if it is reused.

## Not verified here (by design)

- Blender 5.2 on Darek's PC: bpy usage is restricted to APIs
  present in both 4.2 and 5.2, but the on-PC run is the parent's
  live session work after he lands.
- Windows CI: not applicable; this slice touches no Rust crates
  and no app build inputs (jobs/ is standalone Python).
