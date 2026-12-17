"""Bakes the physics caches of an opened file. bake.py starts this in a second Blender.

The caches go to a folder next to the file. The report says how many frames each one has.
"""

import json
import os
import sys
import threading

import bpy

folder = sys.argv[-1]


def _end_with_the_other_blender():
    os.read(0, 1)  # waits until the pipe closes
    os._exit(1)


def _cache(entry):
    modifier = bpy.data.objects[entry["object"]].modifiers[entry["modifier"]]
    return modifier.particle_system.point_cache if modifier.type == "PARTICLE_SYSTEM" else modifier.point_cache


def _bake():
    with open(os.path.join(folder, "job.json"), encoding="utf-8") as file:
        entries = json.load(file)["caches"]
    for entry in entries:
        _cache(entry).use_disk_cache = True
    world = bpy.context.scene.rigidbody_world
    if world:  # Blender cannot switch its cache to disk, and it would only be baked in vain
        world.enabled = False
    bpy.ops.ptcache.free_bake_all()
    bpy.ops.ptcache.bake_all(bake=True)
    written = sorted(os.listdir(os.path.join(folder, "blendcache_scene")))
    caches = []
    for entry in entries:
        name = entry["object"].encode().hex().upper()
        mine = [
            file for file in written if file.startswith(f"{name}_") and file.endswith(f"_{entry['index']:02d}.bphys")
        ]
        caches.append({"name": name, "index": entry["index"], "files": len(mine)})
    return {"caches": caches}


threading.Thread(target=_end_with_the_other_blender, daemon=True).start()
try:
    report = _bake()
except Exception as exc:
    report = {"problem": str(exc).removeprefix("Error: ").strip() or "the bake failed"}
with open(os.path.join(folder, "report.json"), "w", encoding="utf-8") as file:
    json.dump(report, file)
