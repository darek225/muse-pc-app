# Jobs: Blender drivers for proc supervision

Stdlib-only Python drivers run on the PC via `proc_start`. Both
take a params JSON file as `argv[1]`, stream flushed
`JOBPROGRESS <pct> <stage> <detail>` lines on stdout, rewrite a
checkpoint JSON atomically (temp file + `os.replace`) as they go,
and exit 0 on success / 1 on any failure. A supervisor streams the
output, watches the checkpoint's `updated_at`, and pulls preview
PNGs as they land; if the client disconnects, `proc_tail` recovers
the JOBPROGRESS record and supervision resumes.

## The modelling loop

1. Write a build script: a `.py` that uses `bpy` to construct the
   model procedurally (see `examples/chess_queen.py`). No camera
   or lights needed; the driver stages those.
2. Run `blender_model.py` with the build script. It executes the
   script in a clean Blender (factory startup, all objects wiped),
   saves the `.blend`, frames the subject, and renders one preview
   PNG per angle into `output_dir`.
3. Visually review the angle previews (front / three_quarter /
   side / top by default).
4. Iterate the build script and re-run. The `.blend`, checkpoint,
   and previews are overwritten in place each run.

## blender_model.py

Runs ONE Blender invocation with an embedded stage script:

```
blender -b --factory-startup --python <output_dir>/_model_stage.py -- <output_dir>/_model_payload.json
```

Stages: `built` (30) -> `saved` (40) -> `staged` (45) ->
`rendering` per angle (45 + 55/angle) -> `complete` (100).
Staging adds a dedicated `ReviewCam` framed on the world-space
bounding box of all MESH objects, a 3-point AREA light rig if the
scene has no lights, and a neutral mid-grey world background.

| Param | Required | Default | Notes |
|---|---|---|---|
| `build_script` | yes | | `.py` using bpy; exec'd after a clean-slate wipe |
| `output_blend` | yes | | where the model is saved |
| `output_dir` | yes | | previews, checkpoint, stage script, payload |
| `blender` | no | `blender` | Blender binary path |
| `samples` | no | 64 | Cycles samples for previews |
| `preview_max_width` | no | 640 | preview height = 0.85 x width |
| `angles` | no | `["front","three_quarter","side","top"]` | known angle names; unknown ones are skipped with a warning |
| `checkpoint` | no | `<output_dir>/checkpoint.json` | |

Checkpoint shape: `{params, started_at, stage, progress_pct,
output_blend, previews[], angle_timings_s{}, failed_stage,
error, updated_at}`.

## blender_render.py

Renders an existing `.blend` frame by frame (one Blender
invocation per frame, so progress is per-frame), with a scaled
preview PNG per frame under `output_dir/previews/`.

| Param | Required | Default | Notes |
|---|---|---|---|
| `scene` | yes | | `.blend` to render |
| `frame_start` | yes | | first frame |
| `frame_end` | yes | | last frame |
| `samples` | yes | | Cycles samples (guarded; EEVEE-safe) |
| `output_dir` | yes | | `frame_####.png` + `previews/` |
| `blender` | no | `blender` | Blender binary path |
| `preview_max_width` | no | 480 | preview scale cap |
| `checkpoint` | no | `<output_dir>/checkpoint.json` | |

Checkpoint shape: `{params, started_at, last_completed_frame,
total_frames, progress_pct, last_preview_path, updated_at}`.
A preview failure is a warning line, never a render failure.

## Failure and recovery semantics

- Honest failure: Blender background mode swallows Python
  exceptions into exit 0, so the model stage script forces
  `os._exit(3)` after writing a `stage: "failed"` checkpoint
  (with `failed_stage` and the last traceback line in `error`)
  and printing the full traceback to stdout. The outer driver
  propagates any nonzero child exit as exit 1.
- If Blender dies without a failed checkpoint (missing binary,
  crash, kill), the outer model driver writes the failure
  checkpoint itself, preserving any previews/timings already
  recorded.
- Recovery is re-run, not resume: fix the build script or params
  and launch the driver again. Checkpoints and previews from the
  failed run stay on disk as evidence until overwritten.
- A stuck job shows up as a checkpoint whose `updated_at` stops
  advancing; `proc_kill` it, inspect the checkpoint + `proc_tail`
  output, fix, relaunch.
