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
        job = json.load(file)
    entries, fluids = job["caches"], job["fluids"]
    scene = bpy.context.scene
    domains = []
    for number, entry in enumerate(fluids):
        domain = bpy.data.objects[entry["object"]].modifiers[entry["modifier"]].domain_settings
        domain.cache_directory = os.path.join(folder, "blendcache_scene", f"fluid{number}")
        domain.cache_type = "REPLAY"
        domains.append(domain)
    for number, entry in enumerate(entries):
        cache = _cache(entry)
        cache.name = entry["name"] = f"mcp{number}"
        cache.use_disk_cache = True
    world = bpy.context.scene.rigidbody_world
    if world:  # Blender cannot switch its cache to disk, and it would only be baked in vain
        world.enabled = False
    bpy.ops.ptcache.free_bake_all()
    for entry in entries:  # bake_all skips hair dynamics, so each cache is baked the way its panel does it
        with bpy.context.temp_override(point_cache=_cache(entry)):
            bpy.ops.ptcache.bake(bake=True)
    for domain in domains:  # Blender bakes fluids in a job that does not run here; playing the frames writes them
        for frame in range(domain.cache_frame_start, domain.cache_frame_end + 1):
            scene.frame_set(frame)
    written = sorted(os.listdir(os.path.join(folder, "blendcache_scene"))) if entries else []
    caches = []
    for entry in entries:
        index = _cache(entry).index  # Blender numbers the cache when it writes the first frame
        mine = [
            file
            for file in written
            if file.startswith(f"{entry['name']}_") and file.endswith(f"_{index:02d}.bphys")
        ]
        caches.append({"name": entry["name"], "index": index, "files": len(mine)})
    made = [
        len(os.listdir(os.path.join(domain.cache_directory, "data")))
        if os.path.isdir(os.path.join(domain.cache_directory, "data"))
        else 0
        for domain in domains
    ]
    return {"caches": caches, "fluids": [{"files": count} for count in made]}


threading.Thread(target=_end_with_the_other_blender, daemon=True).start()
try:
    report = _bake()
except Exception as exc:
    report = {"problem": str(exc).removeprefix("Error: ").strip() or "the bake failed"}
with open(os.path.join(folder, "report.json"), "w", encoding="utf-8") as file:
    json.dump(report, file)
