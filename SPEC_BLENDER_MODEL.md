# SPEC: Blender modelling driver — reference-driven procedural builds (2026-11-20)

## Why

Darek wants to test real modelling tasks through the link: build
high quality models in Blender on his PC, in the spirit of the X
post workflow he shared (reference image in, subject rebuilt as
procedural code). The transport pieces are already proven
(blender_render.py renders a .blend under proc supervision with
checkpoints and previews). What is missing is the modelling half:
a driver that EXECUTES a procedural build script, saves the model,
and renders review angles so the model can be visually checked and
iterated, plus one real demo build proving the loop end to end.

## Deliverables

1. `jobs/blender_model.py` (repo, beside blender_render.py):
   params JSON argv like the render driver: build_script (path to a
   .py using bpy), output_blend, output_dir, preview angles
   (default 4: front, three-quarter, side, top at sensible
   elevations), preview_max_width, samples. Behavior:
   - runs the build script in a clean Blender (factory startup),
   - saves the resulting .blend to output_blend,
   - stages the scene for review: ensures a camera + neutral studio
     lighting exist (adds a simple 3-point rig + world if the build
     script did not create them), frames the subject's bounding box,
   - renders one PNG per angle into output_dir,
   - writes a checkpoint JSON after each stage (built, saved,
     per-angle rendered) in the same shape family as
     blender_render.py, and emits the same stable
     `JOBPROGRESS <pct> <stage> <detail>` stdout lines so
     proc_tail supervision works unchanged.
   - bpy API usage must be compatible with BOTH Blender 4.2 (VM
     verification) and 5.2 (Darek's PC): no version-specific APIs.
2. `jobs/examples/chess_queen.py`: a real procedural build script
   for the driver: a chess queen built from a lathe/screw profile
   with a crown (sphere-tipped points), beveled edges, a two-tone
   material setup, no external assets. It must look like a finished
   product shot subject, not a grey primitive: materials with
   nodes, smooth shading, sensible proportions.
3. A short section in jobs/README (or the file's docstring if no
   README exists) describing the modelling loop: build script ->
   driver -> angle previews -> visual review -> iterate the script.

## Success criteria

1. On the VM's Blender 4.2.3 (headless, ~/.local/blender-test),
   running the driver under plain exec (not the link) with the
   chess queen example completes exit 0: .blend saved, 4 angle
   PNGs written, checkpoint shows all stages, JOBPROGRESS lines
   present and monotonic.
2. The four preview PNGs are visually verified by the coordinator
   (read them as images): the subject is recognizably a chess
   queen, framed and lit in every angle, no grey-cube failure, no
   missing-material pink, no empty frames.
3. The driver fails honestly: a build script that raises produces
   a nonzero exit, a checkpoint naming the failed stage, and the
   traceback in stdout (recoverable via proc_tail semantics).
4. Repo hygiene: driver + example committed; no changes to
   existing crates or the render driver; `git status` clean apart
   from the new files and this slice's evidence.
5. Evidence file MODEL_EVIDENCE.md maps criteria to outputs and
   includes the preview dimensions and render times per angle.

Explicitly NOT in scope: running on Darek's PC (happens after he
lands, driven by the parent), matching any specific reference image
(that is the live session's work), animation, sculpting, external
asset libraries.
