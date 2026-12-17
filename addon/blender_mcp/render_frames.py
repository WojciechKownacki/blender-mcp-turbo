"""Renders the animation of an opened file. render.py starts this in a second Blender.

Its folder holds the pixels that the .blend file lacks, and takes one byte for every finished
frame and a report at the end.
"""

import json
import os
import shutil
import sys
import threading

import bpy
import numpy as np

folder = sys.argv[-1]


def _end_with_the_other_blender():
    os.read(0, 1)  # waits until the pipe closes
    shutil.rmtree(folder, ignore_errors=True)
    os._exit(1)


def _count(*_args):
    with open(os.path.join(folder, "frames"), "ab") as file:
        file.write(b".")


def _render():
    with open(os.path.join(folder, "painted.json"), encoding="utf-8") as file:
        painted = json.load(file)
    for name, file in painted.items():
        if image := bpy.data.images.get(name):
            pixels = np.load(os.path.join(folder, file))
            if pixels.shape[:2] != tuple(image.size):
                image.scale(*pixels.shape[:2])
            image.pixels.foreach_set(pixels.ravel())
            image.update()
    bpy.app.handlers.render_write.append(_count)
    bpy.ops.render.render(animation=True)


threading.Thread(target=_end_with_the_other_blender, daemon=True).start()
report = {}
try:
    _render()
    if bpy.app.autoexec_fail:
        report["warning"] = "a script or a driver in Python did not run; Blender's preferences do not allow it"
except Exception as exc:
    report["problem"] = str(exc).removeprefix("Error: ").strip()
with open(os.path.join(folder, "report.json"), "w", encoding="utf-8") as file:
    json.dump(report, file)
