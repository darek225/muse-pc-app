#!/usr/bin/env python3
"""Blender modelling driver for Muse PC long-job supervision.

Run on the PC via proc_start (same supervision shape as
blender_render.py). Takes a params JSON file as argv[1]:

    {
      "build_script": "path/to/build.py",   (required; a .py that
                                             builds the model with bpy)
      "output_blend": "path/to/model.blend",(required)
      "output_dir": "path/to/outputs",      (required; angle
                                             previews + checkpoint)
      "blender": "path/to/blender",         (optional, default
                                             "blender")
      "samples": 64,                        (optional, default 64;
                                             Cycles samples for the
                                             review previews)
      "preview_max_width": 640,             (optional, default 640;
                                             preview height is
                                             0.85 * width)
      "angles": ["front", "three_quarter", "side", "top"],
                                            (optional; default those
                                             four, in that order)
      "checkpoint": "path/to/checkpoint.json"
                                            (optional, default
                                             <output_dir>/checkpoint.json)
    }

Runs ONE blender invocation:

    blender -b --factory-startup --python <output_dir>/_model_stage.py
        -- <output_dir>/_model_payload.json

The embedded stage script (written next to the outputs, like the
render driver's frame helper) runs inside Blender and does, in
order:

  build   delete all existing objects (clean slate on top of the
          factory startup scene), then exec the build script file.
  save    bpy.ops.wm.save_as_mainfile(output_blend).
  stage   frame the world-space bounding box of all MESH objects
          with a dedicated "ReviewCam" camera; if the scene has no
          LIGHT objects, add a 3-point studio rig (key/fill/rim
          AREA lights) aimed at the subject; normalize the world
          to a neutral mid-grey Background (0.5 grey, strength 0.6)
          so Cycles previews get a studio backdrop.
  render  Cycles, one PNG per angle into output_dir, camera placed
          at bbox center + direction * (radius / tan(fov/2) * 1.25)
          and aimed at the center. Each angle is timed.

The stage script writes the checkpoint JSON after each stage
(atomically: temp file in the same dir + os.replace):

    {params echo, started_at, stage, progress_pct, output_blend,
     previews: [...], angle_timings_s: {angle: secs},
     failed_stage (null or stage name), error (null or str),
     updated_at}

Stage values: built -> saved -> staged -> rendering (once per
angle) -> complete, or failed (with failed_stage set).

Progress lines on stdout, flushed, in the stable parseable format
shared with blender_render.py:

    JOBPROGRESS <pct> <stage> <detail>

The outer driver streams the child's stdout live (Popen line
iteration) so JOBPROGRESS lines reach a supervisor in real time,
and propagates the child's exit code. Blender background mode
swallows Python exceptions into exit 0, so the stage script
guarantees an honest nonzero exit on failure via os._exit(3)
after flushing stdout and writing the failed checkpoint. If
Blender exits nonzero without a failed checkpoint (e.g. the
binary is missing), the outer driver writes the failure
checkpoint itself.

bpy usage is restricted to APIs present in BOTH Blender 4.2 and
5.2 (bpy.ops.wm.save_as_mainfile, bpy.data objects/cameras/
lights/worlds, mathutils.Vector, scene.cycles.samples, plain
render settings). No version-specific calls.

Stdlib-only Python 3. Exit code 0 on full completion, 1 on any
failure, 2 on bad usage.
"""

import json
import os
import subprocess
import sys
import time

DEFAULT_ANGLES = ["front", "three_quarter", "side", "top"]

# Stage script, executed inside Blender (see module docstring).
# Written next to the outputs as _model_stage.py and passed with
# --python; its payload JSON path arrives as argv after "--".
STAGE_SRC = r'''
import bpy, json, math, os, sys, time, traceback
from mathutils import Vector

ANGLE_DIRS = {
    "front": (0.0, -1.0, 0.18),
    "three_quarter": (1.0, -1.0, 0.55),
    "side": (1.0, 0.0, 0.18),
    "top": (0.25, -0.25, 1.0),
}

_last_pct = [0.0]


def now_iso():
    return time.strftime("%Y-%m-%dT%H:%M:%S%z", time.localtime())


def progress(pct, stage, detail):
    pct = max(float(pct), _last_pct[0])
    _last_pct[0] = pct
    print("JOBPROGRESS %.1f %s %s" % (pct, stage, detail), flush=True)
    return pct


STATE = {}
CHECKPOINT = ""


def write_checkpoint():
    STATE["updated_at"] = now_iso()
    tmp = CHECKPOINT + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(STATE, f, indent=2)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, CHECKPOINT)


def fail(stage_name, pct):
    traceback.print_exc()
    err = traceback.format_exc()
    STATE["stage"] = "failed"
    STATE["failed_stage"] = stage_name
    STATE["error"] = err.strip().splitlines()[-1] if err.strip() else "unknown"
    STATE["progress_pct"] = _last_pct[0]
    try:
        write_checkpoint()
    except Exception:
        traceback.print_exc()
    progress(pct, "failure", "stage %s failed: %s" % (stage_name, STATE["error"]))
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(3)


def compute_bbox(scene):
    mins = Vector((float("inf"),) * 3)
    maxs = Vector((float("-inf"),) * 3)
    found = False
    for obj in scene.objects:
        if obj.type != "MESH":
            continue
        found = True
        for corner in obj.bound_box:
            w = obj.matrix_world @ Vector(corner)
            mins.x = min(mins.x, w.x)
            mins.y = min(mins.y, w.y)
            mins.z = min(mins.z, w.z)
            maxs.x = max(maxs.x, w.x)
            maxs.y = max(maxs.y, w.y)
            maxs.z = max(maxs.z, w.z)
    if not found:
        return Vector((0.0, 0.0, 0.0)), 1.0
    center = (mins + maxs) * 0.5
    radius = max((maxs - mins).length * 0.5, 0.25)
    return center, radius


def aim(obj, center):
    direction = Vector(center) - Vector(obj.location)
    obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


def add_area_light(scene, name, loc, energy, size, center):
    data = bpy.data.lights.new(name, "AREA")
    data.energy = energy
    data.shape = "DISK"
    data.size = size
    obj = bpy.data.objects.new(name, data)
    scene.collection.objects.link(obj)
    obj.location = loc
    aim(obj, center)
    return obj


def main():
    global CHECKPOINT
    argv = sys.argv[sys.argv.index("--") + 1:]
    with open(argv[0], "r", encoding="utf-8") as f:
        payload = json.load(f)
    build_script = payload["build_script"]
    output_blend = payload["output_blend"]
    output_dir = payload["output_dir"]
    samples = int(payload["samples"])
    width = int(payload["preview_max_width"])
    angles = list(payload["angles"])
    CHECKPOINT = payload["checkpoint"]

    STATE.update({
        "params": payload,
        "started_at": now_iso(),
        "stage": "start",
        "progress_pct": 0,
        "output_blend": output_blend,
        "previews": [],
        "angle_timings_s": {},
        "failed_stage": None,
        "error": None,
        "updated_at": now_iso(),
    })
    write_checkpoint()
    progress(0, "start", "build_script=%s" % build_script)

    scene = bpy.context.scene

    # --- Stage: build -------------------------------------------------
    progress(5, "build", "clean slate + exec %s" % build_script)
    try:
        for obj in list(bpy.data.objects):
            bpy.data.objects.remove(obj, do_unlink=True)
        with open(build_script, "r", encoding="utf-8") as f:
            src = f.read()
        code = compile(src, build_script, "exec")
        exec(code, {"__name__": "__main__", "__file__": build_script})
        bpy.context.view_layer.update()
    except Exception:
        fail("build", 5)
    STATE["stage"] = "built"
    STATE["progress_pct"] = progress(30, "built", "build script completed")
    write_checkpoint()

    # --- Stage: save --------------------------------------------------
    progress(35, "save", "saving %s" % output_blend)
    try:
        parent = os.path.dirname(output_blend)
        if parent:
            os.makedirs(parent, exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=output_blend)
    except Exception:
        fail("save", 35)
    STATE["stage"] = "saved"
    STATE["progress_pct"] = progress(40, "saved", output_blend)
    write_checkpoint()

    # --- Stage: stage (camera + lights + world) -----------------------
    progress(42, "stage", "framing subject, review camera + lighting")
    try:
        bpy.context.view_layer.update()
        center, radius = compute_bbox(scene)

        cam_obj = None
        for obj in bpy.data.objects:
            if obj.type == "CAMERA" and obj.name == "ReviewCam":
                cam_obj = obj
                break
        if cam_obj is None:
            cam_data = bpy.data.cameras.new("ReviewCam")
            cam_obj = bpy.data.objects.new("ReviewCam", cam_data)
            scene.collection.objects.link(cam_obj)
        scene.camera = cam_obj

        if not any(o.type == "LIGHT" for o in scene.objects):
            r = radius
            add_area_light(scene, "ReviewKey",
                           center + Vector((1.5 * r, -1.5 * r, 2.0 * r)),
                           800, 2.0, center)
            add_area_light(scene, "ReviewFill",
                           center + Vector((-1.8 * r, -1.2 * r, 0.8 * r)),
                           300, 2.0, center)
            add_area_light(scene, "ReviewRim",
                           center + Vector((0.5 * r, 1.8 * r, 2.2 * r)),
                           600, 1.5, center)

        world = scene.world
        if world is None:
            world = bpy.data.worlds.new("ReviewWorld")
            scene.world = world
        world.use_nodes = True
        bg = None
        out_node = None
        for node in world.node_tree.nodes:
            if node.type == "BACKGROUND":
                bg = node
            elif node.type == "OUTPUT_WORLD":
                out_node = node
        if bg is None:
            bg = world.node_tree.nodes.new("ShaderNodeBackground")
            if out_node is not None:
                world.node_tree.links.new(bg.outputs[0], out_node.inputs[0])
        bg.inputs[0].default_value = (0.5, 0.5, 0.5, 1.0)
        bg.inputs[1].default_value = 0.6
    except Exception:
        fail("stage", 42)
    STATE["stage"] = "staged"
    STATE["progress_pct"] = progress(
        45, "staged", "center=%s radius=%.3f" % (tuple(round(v, 3) for v in center), radius))
    write_checkpoint()

    # --- Stage: render ------------------------------------------------
    try:
        scene.render.engine = "CYCLES"
        scene.cycles.samples = samples
        scene.render.resolution_x = width
        scene.render.resolution_y = int(width * 0.85)
        scene.render.resolution_percentage = 100
        scene.render.image_settings.file_format = "PNG"
        # camera.data.angle is already radians (horizontal FOV).
        # Frame on the smaller of the horizontal/vertical FOV so
        # the bounding sphere fits either way, with a 1.25 margin.
        angle_x = cam_obj.data.angle
        angle_y = 2.0 * math.atan(
            math.tan(angle_x / 2.0)
            * scene.render.resolution_y / float(scene.render.resolution_x))
        half_fov = min(angle_x, angle_y) / 2.0
        dist = radius / math.tan(half_fov) * 1.25
    except Exception:
        fail("render", 45)

    known = [a for a in angles if a in ANGLE_DIRS]
    for a in angles:
        if a not in ANGLE_DIRS:
            progress(_last_pct[0], "warning", "unknown angle %r skipped" % a)
    total = max(len(known), 1)
    for i, name in enumerate(known):
        try:
            direction = Vector(ANGLE_DIRS[name]).normalized()
            cam_obj.location = center + direction * dist
            aim(cam_obj, center)
            path = os.path.join(output_dir, name + ".png")
            scene.render.filepath = path
            t0 = time.time()
            bpy.ops.render.render(write_still=True)
            elapsed = time.time() - t0
            if not os.path.isfile(path):
                raise RuntimeError("render produced no file: %s" % path)
        except Exception:
            fail("render", _last_pct[0])
        STATE["angle_timings_s"][name] = round(elapsed, 3)
        STATE["previews"].append(path)
        STATE["stage"] = "rendering"
        pct = 45.0 + 55.0 * (i + 1) / total
        STATE["progress_pct"] = progress(
            pct, "render", "%s rendered in %.1fs -> %s" % (name, elapsed, path))
        write_checkpoint()

    STATE["stage"] = "complete"
    STATE["progress_pct"] = progress(
        100, "complete", "%d previews in %s" % (len(STATE["previews"]), output_dir))
    write_checkpoint()


main()
'''


def progress(pct, stage, detail):
    print(f"JOBPROGRESS {pct} {stage} {detail}", flush=True)


def now_iso():
    return time.strftime("%Y-%m-%dT%H:%M:%S%z", time.localtime())


def write_checkpoint(path, payload):
    """Atomically rewrite the checkpoint JSON (temp + os.replace)."""
    tmp = f"{path}.tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(payload, f, indent=2)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)


def write_failure_checkpoint(checkpoint, params, output_blend, started_at,
                             last_pct, failed_stage, error):
    """Write (or refresh) a failed checkpoint in the stage shape.

    Preserves previews/timings from an existing checkpoint when one
    is already on disk, so a mid-render kill keeps its evidence.
    """
    state = {}
    if os.path.isfile(checkpoint):
        try:
            with open(checkpoint, "r", encoding="utf-8") as f:
                existing = json.load(f)
            if isinstance(existing, dict):
                state = existing
        except Exception:
            state = {}
    state.setdefault("params", params)
    state.setdefault("started_at", started_at)
    state.setdefault("output_blend", output_blend)
    state.setdefault("previews", [])
    state.setdefault("angle_timings_s", {})
    state["stage"] = "failed"
    state["progress_pct"] = last_pct
    state["failed_stage"] = failed_stage
    state["error"] = error
    state["updated_at"] = now_iso()
    write_checkpoint(checkpoint, state)
    return state


def checkpoint_failed_stage(checkpoint):
    """Return the failed_stage if the checkpoint on disk says failed."""
    try:
        with open(checkpoint, "r", encoding="utf-8") as f:
            state = json.load(f)
        if isinstance(state, dict) and state.get("stage") == "failed":
            return state.get("failed_stage") or "unknown"
    except Exception:
        pass
    return None


def main(argv):
    if len(argv) != 2:
        print("usage: blender_model.py <params.json>", file=sys.stderr)
        return 2
    with open(argv[1], "r", encoding="utf-8") as f:
        params = json.load(f)

    build_script = os.path.abspath(params["build_script"])
    output_blend = os.path.abspath(params["output_blend"])
    output_dir = os.path.abspath(params["output_dir"])
    blender = params.get("blender") or "blender"
    samples = int(params.get("samples", 64))
    preview_max_width = int(params.get("preview_max_width", 640))
    angles = list(params.get("angles") or DEFAULT_ANGLES)
    checkpoint = params.get("checkpoint") or os.path.join(
        output_dir, "checkpoint.json")
    checkpoint = os.path.abspath(checkpoint)

    os.makedirs(output_dir, exist_ok=True)
    blend_parent = os.path.dirname(output_blend)
    if blend_parent:
        os.makedirs(blend_parent, exist_ok=True)

    stage_path = os.path.join(output_dir, "_model_stage.py")
    with open(stage_path, "w", encoding="utf-8") as f:
        f.write(STAGE_SRC)
    payload = {
        "build_script": build_script,
        "output_blend": output_blend,
        "output_dir": output_dir,
        "samples": samples,
        "preview_max_width": preview_max_width,
        "angles": angles,
        "checkpoint": checkpoint,
    }
    payload_path = os.path.join(output_dir, "_model_payload.json")
    with open(payload_path, "w", encoding="utf-8") as f:
        json.dump(payload, f, indent=2)

    started_at = now_iso()
    progress(0, "start",
             f"build={build_script} samples={samples} angles={angles}")
    cmd = [
        blender, "-b", "--factory-startup",
        "--python", stage_path, "--", payload_path,
    ]
    progress(0, "launch", " ".join(cmd))

    last_pct = 0.0
    try:
        proc = subprocess.Popen(cmd, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True,
                                bufsize=1)
    except Exception as e:
        write_failure_checkpoint(checkpoint, params, output_blend,
                                 started_at, last_pct, "launch",
                                 f"could not start blender: {e}")
        progress(0, "failure", f"could not start blender: {e}")
        return 1

    # Stream the child live so JOBPROGRESS lines reach the
    # supervisor in real time; track the last pct for our own
    # failure line so outer lines stay monotonic too.
    with proc:
        for line in proc.stdout:
            print(line, end="", flush=True)
            if line.startswith("JOBPROGRESS "):
                parts = line.split(None, 3)
                if len(parts) >= 2:
                    try:
                        last_pct = max(last_pct, float(parts[1]))
                    except ValueError:
                        pass
        rc = proc.wait()

    if rc != 0:
        failed_stage = checkpoint_failed_stage(checkpoint)
        if failed_stage is None:
            # Blender died without a failed checkpoint (missing
            # binary, crash, kill): write one ourselves.
            prev_stage = None
            try:
                with open(checkpoint, "r", encoding="utf-8") as f:
                    prev_stage = json.load(f).get("stage")
            except Exception:
                prev_stage = None
            write_failure_checkpoint(
                checkpoint, params, output_blend, started_at, last_pct,
                prev_stage or "launch",
                f"blender exited {rc} without a failure checkpoint")
            failed_stage = prev_stage or "launch"
        progress(last_pct, "failure",
                 f"blender exited {rc}; failed_stage={failed_stage}")
        return 1

    if not os.path.isfile(output_blend):
        write_failure_checkpoint(checkpoint, params, output_blend,
                                 started_at, last_pct, "save",
                                 "blender exited 0 but no .blend was saved")
        progress(last_pct, "failure",
                 f"blender exited 0 but {output_blend} is missing")
        return 1

    progress(100, "complete",
             f"model={output_blend} previews in {output_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
