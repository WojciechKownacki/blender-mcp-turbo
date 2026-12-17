"""The `bake` method: cloth, soft bodies and particles baked in a second Blender without a window.

Baking in the open window holds it until the last frame is done. Here the second Blender works
on a copy of the scene and writes the caches to a folder. The scene then reads them from there as
external caches, so scrubbing the timeline shows the baked motion at once.
"""

import json
import os
import shutil
import tempfile
import time

import bpy

from . import jobs
from .jobs import ToolError
from .look import take_keys
from .render import second_blender
from .steps import run_in_editor

TYPES = {"CLOTH": "cloth", "SOFT_BODY": "soft body"}


def _caches():
    """(object, modifier, what it is, its point cache) for everything that can be baked."""
    found = []
    for ob in bpy.context.scene.objects:
        for modifier in ob.modifiers:
            if modifier.type in TYPES:
                found.append((ob, modifier, TYPES[modifier.type], modifier.point_cache))
            elif modifier.type == "PARTICLE_SYSTEM" and modifier.particle_system.settings.type == "EMITTER":
                found.append((ob, modifier, "particles", modifier.particle_system.point_cache))
    return found


def _free_folder(blend):
    if blend:
        return os.path.join(os.path.dirname(blend), f"blendcache_{os.path.splitext(os.path.basename(blend))[0]}_mcp")
    return os.path.join(tempfile.gettempdir(), f"blender-mcp-baked-{os.getpid()}")


def bake(job):
    """Bake every cloth, soft body and particle system of the scene; frames [first, last] sets their range."""
    params = job.params
    take_keys(params, {"frames"}, "bake")
    frames = params.get("frames")
    if frames and not (len(frames) == 2 and frames[0] <= frames[1]):
        raise ToolError("frames is [first, last]")
    found = _caches()
    if not found:
        raise ToolError("nothing to bake: the scene has no cloth, soft body or particle system that emits")
    for _, _, _, cache in found:
        if frames:
            cache.frame_start, cache.frame_end = frames
    expected = sum(cache.frame_end - cache.frame_start + 1 for *_, cache in found)
    folder = tempfile.mkdtemp(prefix="blender-mcp-")
    second = os.path.join(folder, "scene.blend")
    entries = [
        {"object": ob.name, "modifier": modifier.name, "kind": kind, "index": list(ob.modifiers).index(modifier)}
        for ob, modifier, kind, _ in found
    ]
    blender = None
    try:
        run_in_editor("VIEW_3D", lambda: bpy.ops.wm.save_as_mainfile(filepath=second, copy=True, compress=False))
        with open(os.path.join(folder, "job.json"), "w", encoding="utf-8") as file:
            json.dump({"caches": entries}, file)
        blender = second_blender(second, folder, "bake_frames.py")
        written = os.path.join(folder, "blendcache_scene")
        began = time.perf_counter()
        while blender.poll() is None:
            done = len(os.listdir(written)) if os.path.isdir(written) else 0
            job.progress = (min(done, expected), expected)
            yield jobs.WAITING
        report_file = os.path.join(folder, "report.json")
        if not os.path.exists(report_file):
            raise ToolError(f"the second Blender ended with code {blender.returncode} before it had baked anything")
        with open(report_file, encoding="utf-8") as file:
            report = json.load(file)
        if "problem" in report:
            raise ToolError(report["problem"])
        target = _free_folder(bpy.data.filepath)
        shutil.rmtree(target, ignore_errors=True)
        shutil.copytree(written, target)
    finally:
        if blender:
            blender.kill()
            blender.communicate()
        shutil.rmtree(folder, ignore_errors=True)
    results = []
    for (ob, _modifier, kind, cache), entry in zip(found, report["caches"], strict=True):
        if not entry["files"]:
            raise ToolError(f"the second Blender wrote no frames for {kind} of {ob.name!r}")
        cache.use_disk_cache = False
        cache.name, cache.filepath, cache.index = entry["name"], target, entry["index"]
        cache.use_external = True
        results.append(
            {"object": ob.name, "kind": kind, "frames": entry["files"], "range": [cache.frame_start, cache.frame_end]}
        )
    return {"baked": results, "folder": target, "seconds": round(time.perf_counter() - began, 1)}
