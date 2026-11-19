#!/usr/bin/env python3
"""Blender render driver for Muse PC long-job supervision.

Run on the PC via proc_start (SPEC_LONG_JOBS.md, gap 5). Takes a
params JSON file as argv[1]:

    {
      "scene": "path/to/scene.blend",       (required)
      "frame_start": 1,                     (required)
      "frame_end": 24,                      (required)
      "samples": 64,                        (required)
      "output_dir": "path/to/outputs",      (required)
      "blender": "path/to/blender",         (optional, default "blender")
      "preview_max_width": 480,             (optional, default 480)
      "checkpoint": "path/to/checkpoint.json"
                                            (optional, default
                                             <output_dir>/checkpoint.json)
    }

Renders ONE blender invocation per frame so progress and the
checkpoint advance at real frame granularity:

    blender -b <scene> -o <output_dir>/frame_#### -F PNG -f <n>
        --python-expr <helper>

The per-frame helper (embedded below, written next to the outputs
as _frame_helper.py and passed with --python) sets
scene.cycles.samples (guarded try/except: EEVEE scenes have no
Cycles settings) and, after the render, loads the rendered image
in bpy, scales it to preview_max_width and saves
<output_dir>/previews/frame_<n>.png. A preview failure logs a
JOBPROGRESS warning line and never fails the render.

After each frame completes, the checkpoint JSON is atomically
rewritten (temp file in the same dir + os.replace):

    {params echo, started_at, last_completed_frame, total_frames,
     progress_pct, last_preview_path, updated_at}

Progress lines on stdout, flushed, in a stable parseable format:

    JOBPROGRESS <pct> <stage> <detail>

printed at start, per frame, and at completion/failure.

Supervisor loop (client behavior, the point of this driver):
  1. proc_start this driver with the params file.
  2. Stream its output; grep JOBPROGRESS lines for progress.
  3. On a new preview (checkpoint's last_preview_path changes),
     file_read the preview PNG and inspect it.
  4. On a bad or stuck checkpoint (updated_at not advancing beyond
     a threshold, a failure stage, or a preview that looks wrong),
     proc_kill the driver and relaunch it with fixed params.
  5. If the client disconnects mid-render, proc_tail recovers the
     JOBPROGRESS record and proc_list shows started_at /
     last_output_at / exit_code, so supervision resumes instead of
     restarting blind.

Stdlib-only Python 3. Exit code 0 on full completion, 1 on any
frame failure (rendering stops at the first failed frame).
"""

import json
import os
import subprocess
import sys
import time

# Preview helper, executed inside a second short Blender
# invocation per frame (see render_frame): loads the rendered PNG
# in bpy, scales it to preview_max_width, saves the preview.
# Samples are set separately, by the --python-expr on the render
# invocation itself (Blender runs --python-expr in argument order,
# so placing it before -f applies it before the render).
HELPER_SRC = r'''
import bpy, os, sys

argv = sys.argv[sys.argv.index("--") + 1:]
src_png, preview_path, max_width = argv[0], argv[1], int(argv[2])
img = bpy.data.images.load(src_png)
w, h = img.size[0], img.size[1]
if w > max_width and w > 0:
    scale = max_width / float(w)
    img.scale(max_width, max(1, int(h * scale)))
os.makedirs(os.path.dirname(preview_path), exist_ok=True)
img.filepath_raw = preview_path
img.file_format = "PNG"
img.save()
print("preview saved:", preview_path)
'''

# Pre-render expression for the render invocation: set Cycles
# samples when the scene uses Cycles; EEVEE has no cycles attr
# chain we can rely on, so guard everything.
SAMPLES_EXPR = (
    "import bpy\n"
    "try:\n"
    "    bpy.context.scene.cycles.samples = {samples}\n"
    "except Exception as e:\n"
    "    print('samples not set (non-Cycles?):', e)\n"
)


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


def render_frame(blender, scene, output_dir, frame, samples,
                 preview_max_width, helper_path, pct_done):
    """Render one frame; return (frame_png, preview_png_or_None)."""
    out_prefix = os.path.join(output_dir, "frame_")
    cmd = [
        blender, "-b", scene,
        "-o", out_prefix + "####",
        "-F", "PNG",
        "--python-expr", SAMPLES_EXPR.format(samples=int(samples)),
        "-f", str(frame),
    ]
    progress(pct_done, "render", f"frame {frame}: {' '.join(cmd)}")
    r = subprocess.run(cmd, stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, text=True)
    if r.stdout:
        print(r.stdout, end="", flush=True)
    frame_png = os.path.join(output_dir, f"frame_{frame:04d}.png")
    if r.returncode != 0 or not os.path.isfile(frame_png):
        raise RuntimeError(
            f"blender exited {r.returncode} for frame {frame}; "
            f"output present: {os.path.isfile(frame_png)}")
    # Preview: separate short Blender invocation; failure is a
    # warning, never a render failure.
    preview_png = os.path.join(output_dir, "previews", f"frame_{frame}.png")
    pcmd = [
        blender, "-b", "--python", helper_path, "--",
        frame_png, preview_png, str(preview_max_width),
    ]
    try:
        pr = subprocess.run(pcmd, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True,
                            timeout=300)
        if pr.returncode != 0 or not os.path.isfile(preview_png):
            progress(pct_done, "warning",
                     f"preview failed for frame {frame} "
                     f"(exit {pr.returncode}); continuing")
            return frame_png, None
    except Exception as e:  # preview must never fail the render
        progress(pct_done, "warning",
                 f"preview failed for frame {frame}: {e}; continuing")
        return frame_png, None
    return frame_png, preview_png


def main(argv):
    if len(argv) != 2:
        print("usage: blender_render.py <params.json>", file=sys.stderr)
        return 2
    with open(argv[1], "r", encoding="utf-8") as f:
        params = json.load(f)

    scene = params["scene"]
    frame_start = int(params["frame_start"])
    frame_end = int(params["frame_end"])
    samples = int(params["samples"])
    output_dir = params["output_dir"]
    blender = params.get("blender") or "blender"
    preview_max_width = int(params.get("preview_max_width", 480))
    checkpoint = params.get("checkpoint") or os.path.join(
        output_dir, "checkpoint.json")

    total_frames = frame_end - frame_start + 1
    if total_frames < 1:
        progress(0, "failure",
                 f"empty frame range {frame_start}..{frame_end}")
        return 1
    os.makedirs(output_dir, exist_ok=True)
    os.makedirs(os.path.join(output_dir, "previews"), exist_ok=True)

    helper_path = os.path.join(output_dir, "_frame_helper.py")
    with open(helper_path, "w", encoding="utf-8") as f:
        f.write(HELPER_SRC)

    started_at = now_iso()
    state = {
        "params": params,
        "started_at": started_at,
        "last_completed_frame": None,
        "total_frames": total_frames,
        "progress_pct": 0,
        "last_preview_path": None,
        "updated_at": started_at,
    }
    write_checkpoint(checkpoint, state)
    progress(0, "start",
             f"frames {frame_start}..{frame_end} samples={samples} "
             f"scene={scene}")

    done = 0
    for frame in range(frame_start, frame_end + 1):
        try:
            _png, preview = render_frame(
                blender, scene, output_dir, frame, samples,
                preview_max_width, helper_path,
                round(100.0 * done / total_frames, 1))
        except Exception as e:
            state["updated_at"] = now_iso()
            write_checkpoint(checkpoint, state)
            pct = round(100.0 * done / total_frames, 1)
            progress(pct, "failure", f"frame {frame}: {e}")
            return 1
        done += 1
        pct = round(100.0 * done / total_frames, 1)
        state["last_completed_frame"] = frame
        state["progress_pct"] = pct
        if preview:
            state["last_preview_path"] = preview
        state["updated_at"] = now_iso()
        write_checkpoint(checkpoint, state)
        progress(pct, "frame",
                 f"completed {frame} ({done}/{total_frames}) "
                 f"preview={preview}")

    progress(100, "complete",
             f"{total_frames} frames in {output_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
