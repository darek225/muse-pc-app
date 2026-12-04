#!/usr/bin/env python3
"""Persistent COM/Python driver for Muse PC (SPEC_DRIVER.md).

Run on the PC as a resident proc via proc_start:

    python pycom_driver.py

Wire protocol (shared with jobs/blender_driver.py): the driver
prints a ready line on startup, then for each request line on
stdin (one JSON object {"id": <int>, "op": <string>, ...}) prints
exactly one response line on stdout: the sentinel
"@@DRIVER@@ " followed by a JSON object {"id": <echoed id>,
"ok": bool, ...}. Errors are DATA (ok:false), never exceptions
that kill the loop: a bad line, a failing snippet, or a missing
SolidWorks instance all answer and the driver stays alive.

Ops:
  ping      -> {ok, pong:true, python_version}
  exec      -> {code}: exec in the persistent namespace; a
               namespace variable named `result` set by the
               snippet is returned (JSON value if serializable,
               else repr) under "result"; captured prints ride
               under "stdout" (truncated to 4000 chars)
  eval      -> {expr}: eval in the same namespace; value under
               "result" (JSON value or repr)
  sw_attach -> attach to a RUNNING SolidWorks via
               win32com.client.GetActiveObject only (never
               launches SolidWorks); the object is kept in the
               namespace as `sw`. Unavailable COM / no running
               instance answers {ok:false, attached:false} data.
  sw_info   -> {ok, active_doc:{title, type}} from sw.ActiveDoc;
               error data when not attached
  shutdown  -> respond ok, exit 0

win32com is imported lazily inside sw_attach only, so this
driver runs (and is suite-tested) on machines without it.

Stdlib-only CPython 3.
"""

import contextlib
import io
import json
import platform
import sys
import traceback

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


class PycomDriver:
    def __init__(self):
        # One persistent namespace for the driver's lifetime:
        # exec/eval share it, so state survives across calls.
        self.ns = {"__name__": "__driver__"}
        self.sw = None

    def op_ping(self, req_id, _req):
        return {
            "id": req_id,
            "ok": True,
            "pong": True,
            "python_version": platform.python_version(),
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

    def op_sw_attach(self, req_id, _req):
        # Lazy import: the driver must run where win32com does
        # not exist (test VMs). GetActiveObject ONLY: attaching
        # must never launch a SolidWorks instance.
        try:
            import win32com.client  # noqa: PLC0415
        except Exception as exc:  # noqa: BLE001 - unavailability is data
            return {
                "id": req_id,
                "ok": False,
                "attached": False,
                "error": f"win32com unavailable: {exc}",
            }
        try:
            sw = win32com.client.GetActiveObject("SldWorks.Application")
        except Exception as exc:  # noqa: BLE001 - no running instance is data
            return {
                "id": req_id,
                "ok": False,
                "attached": False,
                "error": f"no running SolidWorks instance: {exc}",
            }
        self.sw = sw
        self.ns["sw"] = sw
        out = {"id": req_id, "ok": True, "attached": True}
        try:
            revision = sw.RevisionNumber
            out["revision"] = revision() if callable(revision) else revision
        except Exception:  # noqa: BLE001 - revision is best-effort
            out["revision"] = None
        return out

    def op_sw_info(self, req_id, _req):
        if self.sw is None:
            return {
                "id": req_id,
                "ok": False,
                "attached": False,
                "error": "not attached: call sw_attach first",
            }
        try:
            doc = self.sw.ActiveDoc
            if doc is None:
                return {"id": req_id, "ok": True, "attached": True, "active_doc": None}
            title = doc.GetTitle
            dtype = doc.GetType
            return {
                "id": req_id,
                "ok": True,
                "attached": True,
                "active_doc": {
                    "title": title() if callable(title) else title,
                    "type": dtype() if callable(dtype) else dtype,
                },
            }
        except Exception as exc:  # noqa: BLE001 - COM failures are data
            return err_obj(req_id, exc)

    def dispatch(self, req):
        req_id = req.get("id", 0)
        op = req.get("op", "")
        handler = {
            "ping": self.op_ping,
            "exec": self.op_exec,
            "eval": self.op_eval,
            "sw_attach": self.op_sw_attach,
            "sw_info": self.op_sw_info,
        }.get(op)
        if handler is None:
            return {"id": req_id, "ok": False, "error": "unknown op"}, False
        return handler(req_id, req), op == "shutdown"

    def run(self):
        emit({
            "id": 0,
            "ok": True,
            "ready": True,
            "driver": "pycom",
            "python_version": platform.python_version(),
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
                response, _ = self.dispatch(req)
            except Exception as exc:  # noqa: BLE001 - last-resort guard
                response = err_obj(req.get("id", 0), exc)
            emit(response)
        return 0


if __name__ == "__main__":
    sys.exit(PycomDriver().run())
