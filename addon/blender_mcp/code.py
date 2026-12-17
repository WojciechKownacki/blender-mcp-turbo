"""Runs Python code from the client. It can do anything, so the user is asked first."""

import ast
import contextlib
import io
import math
import threading

import bmesh
import bpy
import mathutils
import numpy

from .jobs import ToolError, interactive_operators, interrupt, interruptible
from .values import plain

MAX_OUTPUT = 20_000


def _counts():
    properties = bpy.data.bl_rna.properties
    return tuple(len(getattr(bpy.data, prop.identifier)) for prop in properties if prop.type == "COLLECTION")


class _Watch:
    """Notices whether code changed anything that undo would take back.

    Blender evaluates the scene again after a change, and the handler then sees what was tagged;
    new and removed data-blocks show in the counts. Code that only reads leaves neither behind and
    so gets no undo step of its own, or the next undo would take that one and change nothing.
    A custom property written from Python is not noticed by either.
    """

    def __init__(self):
        self.evaluated = False
        self._before = _counts()
        bpy.app.handlers.depsgraph_update_post.append(self._update)

    def _update(self, _scene, graph):
        self.evaluated = self.evaluated or len(graph.updates) > 0

    def changed(self):
        return self.evaluated or _counts() != self._before

    def close(self):
        if self._update in bpy.app.handlers.depsgraph_update_post:  # opening a file empties the list
            bpy.app.handlers.depsgraph_update_post.remove(self._update)


def python(job):
    """Execute code; the value of its last expression, or of `result`, comes back."""
    source, timeout = job.params.get("code"), job.params.get("timeout", 60)
    if not isinstance(source, str):
        raise ToolError("code must be text")
    try:
        tree = ast.parse(source, "<code>")
        last = None
        if tree.body and isinstance(tree.body[-1], ast.Expr):
            last = compile(ast.Expression(tree.body.pop().value), "<code>", "eval")
        body = compile(tree, "<code>", "exec")
    except SyntaxError as exc:
        raise ToolError(f"SyntaxError: {exc.msg} (line {exc.lineno})") from None
    space = {"bpy": bpy, "bmesh": bmesh, "mathutils": mathutils, "math": math, "np": numpy, "__name__": "__mcp__"}
    output = io.StringIO()
    alarm = threading.Timer(timeout, interrupt, (lambda running: running is job, f"it ran for more than {timeout} s"))
    alarm.daemon = True
    alarm.start()
    watch = _Watch()
    try:
        try:
            with interruptible(job), contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                exec(body, space)
                value = eval(last, space) if last else space.get("result")
        except ToolError as exc:
            exc.data["output"] = output.getvalue()[-MAX_OUTPUT:]
            raise
        except Exception as exc:
            lines = [frame.tb_lineno for frame in _frames(exc.__traceback__)]
            where = f" (line {lines[-1]})" if lines else ""
            raise ToolError(f"{type(exc).__name__}: {exc}{where}", output=output.getvalue()[-MAX_OUTPUT:]) from None
        finally:
            alarm.cancel()
        bpy.context.view_layer.update()
        job.unchanged = not watch.changed()
    finally:
        watch.close()
    text = output.getvalue()
    if len(text) > MAX_OUTPUT:
        text = f"... {len(text) - MAX_OUTPUT} characters left out ...\n{text[-MAX_OUTPUT:]}"
    result = {"result": plain(value, limit=1000), "output": text}
    waiting = interactive_operators()
    if waiting:
        result["warning"] = f"{waiting[0]} waits for the mouse now; the user has to end it with Esc"
    return result


def _frames(trace):
    """The parts of a traceback that lie in the client's code."""
    while trace:
        if trace.tb_frame.f_code.co_filename == "<code>":
            yield trace
        trace = trace.tb_next
