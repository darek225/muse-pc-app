#!/usr/bin/env python3
"""Persistent Blender driver for Muse PC (SPEC_DRIVER.md).

Runs INSIDE Blender as a resident proc via proc_start:

    blender -b --python jobs/blender_driver.py -- <workdir>

Wire protocol (shared with jobs/pycom_driver.py): the driver
prints a ready line on startup, then for each request line on
stdin (one JSON object {"id": <int>, "op": <string>, ...})
prints exactly one response line on stdout: the sentinel
"@@DRIVER@@ " followed by a JSON object {"id": <echoed id>,
"ok": bool, ...}. Blender's own background-mode output (banners,
render progress) is noise on the same stdout; it never carries
the sentinel, so the client filters by sentinel + id.

Errors are DATA (ok:false), never exceptions that kill the
loop: a bad line or a failing snippet answers and the driver
stays alive.

Ops:
  ping     -> {ok, pong:true, objects, file}
  exec     -> {code}: exec in the persistent namespace (seeded
              with bpy and mathutils.Vector); a namespace
              variable named `result` set by the snippet is
              returned (JSON value if serializable, else repr)
              under "result"; captured prints ride under
              "stdout" (truncated to 4000 chars)
  eval     -> {expr}: eval in the same namespace; value under
              "result" (JSON value or repr)
  open     -> {path}: bpy.ops.wm.open_mainfile; answers the
              object count
  save     -> {path}: bpy.ops.wm.save_as_mainfile
  preview  -> {path, width=320, samples=4}: render the current
              scene to path at width x width*0.85 (engine kept;
              Cycles sample count set when the engine is Cycles);
              the original resolution is restored afterwards
  shutdown -> respond ok, exit 0

Blender 4.2 and 5.2 APIs only. Stdlib + bpy/mathutils only.
"""

import contextlib
import io
import json
import os
import sys
import traceback

import bpy
from mathutils import Vector

SENTINEL = "@@DRIVER@@ "
STDOUT_CAP = 4000


def emit(obj):
    sys.stdout.write(SENTINEL + json.dumps(obj) + "\n")
    sys.stdout.flush()


def serializable(value):
    """(True, json_value) if value round-trips through JSON,
    else (False, repr(value))."""
    try:
        json.dumps(value)
        return True, value
    except (TypeError, ValueError):
        return False, repr(value)


def err_obj(req_id, exc):
    return {
        "id": req_id,
        "ok": False,
        "error": str(exc),
        "traceback": "".join(traceback.format_exc().splitlines(keepends=True)[-5:]),
    }


class BlenderDriver:
    def __init__(self, workdir):
        self.workdir = workdir
        # One persistent namespace for the driver's lifetime,
        # seeded with bpy (and Vector) so snippets can work
        # bare: `bpy.ops...`, `Vector((1, 2, 3))`.
        self.ns = {"__name__": "__driver__", "bpy": bpy, "Vector": Vector}

    def op_ping(self, req_id, _req):
        return {
            "id": req_id,
            "ok": True,
            "pong": True,
            "objects": len(bpy.data.objects),
            "file": bpy.data.filepath,
        }

    def op_exec(self, req_id, req):
        code = req.get("code", "")
        self.ns.pop("result", None)
        buf = io.StringIO()
        try:
            with contextlib.redirect_stdout(buf):
                exec(compile(code, "<driver-exec>", "exec"), self.ns)
        except Exception as exc:  # noqa: BLE001 - errors are data
            out = err_obj(req_id, exc)
            out["stdout"] = buf.getvalue()[:STDOUT_CAP]
            return out
        out = {"id": req_id, "ok": True, "stdout": buf.getvalue()[:STDOUT_CAP]}
        if "result" in self.ns:
            _, value = serializable(self.ns["result"])
            out["result"] = value
        return out

    def op_eval(self, req_id, req):
        expr = req.get("expr", "")
        try:
            value = eval(compile(expr, "<driver-eval>", "eval"), self.ns)
        except Exception as exc:  # noqa: BLE001 - errors are data
            return err_obj(req_id, exc)
        _, value = serializable(value)
        return {"id": req_id, "ok": True, "result": value}

    def op_open(self, req_id, req):
        path = req.get("path", "")
        try:
            bpy.ops.wm.open_mainfile(filepath=path)
        except Exception as exc:  # noqa: BLE001 - errors are data
            return err_obj(req_id, exc)
        return {
            "id": req_id,
            "ok": True,
            "objects": len(bpy.data.objects),
            "file": bpy.data.filepath,
        }

    def op_save(self, req_id, req):
        path = req.get("path", "")
        try:
            bpy.ops.wm.save_as_mainfile(filepath=path)
        except Exception as exc:  # noqa: BLE001 - errors are data
            return err_obj(req_id, exc)
        return {"id": req_id, "ok": True, "file": bpy.data.filepath}

    def op_preview(self, req_id, req):
        path = req.get("path", "")
        width = int(req.get("width", 320))
        samples = int(req.get("samples", 4))
        scene = bpy.context.scene
        render = scene.render
        orig = (render.resolution_x, render.resolution_y, render.resolution_percentage, render.filepath)
        try:
            render.resolution_x = width
            render.resolution_y = int(width * 0.85)
            render.resolution_percentage = 100
            if scene.render.engine == "CYCLES":
                try:
                    scene.cycles.samples = samples
                except Exception:  # noqa: BLE001 - samples are best-effort
                    pass
            render.filepath = path
            bpy.ops.render.render(write_still=True)
        except Exception as exc:  # noqa: BLE001 - errors are data
            return err_obj(req_id, exc)
        finally:
            render.resolution_x, render.resolution_y, render.resolution_percentage, render.filepath = orig
        return {"id": req_id, "ok": True, "preview": path}

    def dispatch(self, req):
        req_id = req.get("id", 0)
        op = req.get("op", "")
        handler = {
            "ping": self.op_ping,
            "exec": self.op_exec,
            "eval": self.op_eval,
            "open": self.op_open,
            "save": self.op_save,
            "preview": self.op_preview,
        }.get(op)
        if handler is None:
            return {"id": req_id, "ok": False, "error": "unknown op"}
        return handler(req_id, req)

    def run(self):
        emit({
            "id": 0,
            "ok": True,
            "ready": True,
            "driver": "blender",
            "blender_version": bpy.app.version_string,
            "workdir": self.workdir,
        })
        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                req = json.loads(line)
                if not isinstance(req, dict):
                    raise ValueError("request is not a JSON object")
            except Exception as exc:  # noqa: BLE001 - a bad line never kills the driver
                emit({"id": 0, "ok": False, "error": f"parse error: {exc}"})
                continue
            if req.get("op") == "shutdown":
                emit({"id": req.get("id", 0), "ok": True, "shutdown": True})
                return 0
            try:
                response = self.dispatch(req)
            except Exception as exc:  # noqa: BLE001 - last-resort guard
                response = err_obj(req.get("id", 0), exc)
            emit(response)
        return 0


def main():
    argv = sys.argv
    workdir = ""
    if "--" in argv:
        rest = argv[argv.index("--") + 1:]
        if rest:
            workdir = rest[0]
    if workdir:
        os.makedirs(workdir, exist_ok=True)
    return BlenderDriver(workdir).run()


if __name__ == "__main__":
    sys.exit(main())
