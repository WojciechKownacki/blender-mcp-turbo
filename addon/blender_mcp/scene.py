"""Methods that read: the scene, any data by path, and the health of meshes."""

import fnmatch

import bpy
import numpy as np

from .jobs import ToolError
from .steps import bounds
from .values import describe, get, label, nearest, number, plain

FILTERS = {"name", "type", "collection", "offset", "limit", "check"}


def _object_entry(obj, graph):
    entry = {"name": obj.name, "type": obj.type}
    if obj.parent:
        entry["parent"] = obj.parent.name
    found = bounds(obj, graph)
    if found:
        entry["min"], entry["max"] = ([number(part) for part in corner] for corner in found)
    else:
        entry["location"] = [number(part) for part in obj.matrix_world.translation]
    if obj.type == "MESH":
        entry["faces"] = len(obj.data.polygons)
    if obj.modifiers:
        entry["modifiers"] = [f"{item.name} ({item.type})" for item in obj.modifiers]
    materials = [slot.material.name for slot in obj.material_slots if slot.material]
    if materials:
        entry["materials"] = materials
    if not obj.visible_get():
        entry["hidden"] = True
    return entry


def _arrays(mesh, body):
    """Append the arrays of a mesh to the body; the server examines them (check.rs)."""
    counts = len(mesh.vertices), len(mesh.loops), len(mesh.polygons)
    entry = {"at": sum(map(len, body)), "vertices": counts[0], "corners": counts[1], "faces": counts[2]}
    vertices = np.empty(counts[0] * 3, np.float32)
    mesh.attributes["position"].data.foreach_get("vector", vertices)
    corners, starts = np.empty(counts[1], np.intc), np.empty(counts[2], np.uintc)
    if counts[2]:
        mesh.attributes[".corner_vert"].data.foreach_get("value", corners)
        mesh.polygons.foreach_get("loop_start", starts)
    used = np.zeros(len(mesh.edges), bool)
    if len(used) and counts[1]:
        edges = np.empty(counts[1], np.intc)
        mesh.attributes[".corner_edge"].data.foreach_get("value", edges)
        used[edges] = True
    entry["loose_edges"] = int(len(used) - used.sum())
    body += [vertices.tobytes(), corners.tobytes(), starts.tobytes()]
    return entry


def scene(job):
    """Overview of the scene and a page of its objects."""
    params, current = job.params, bpy.context.scene
    unknown = next((key for key in params if key not in FILTERS), None)
    if unknown:
        raise ToolError(f"unknown key {unknown!r}{nearest(unknown, FILTERS)}; scene takes {', '.join(sorted(FILTERS))}")
    found = list(current.objects)
    if params.get("collection"):
        wanted = bpy.data.collections.get(params["collection"])
        if wanted is None:
            names = bpy.data.collections.keys()
            raise ToolError(f"no collection {params['collection']!r}{nearest(params['collection'], names)}")
        found = list(wanted.all_objects)
    if params.get("type"):
        found = [obj for obj in found if obj.type == params["type"].upper()]
    if params.get("name"):
        found = [obj for obj in found if fnmatch.fnmatchcase(obj.name, params["name"])]
    offset, limit = params.get("offset", 0), params.get("limit", 50)
    bpy.context.view_layer.update()
    graph = bpy.context.evaluated_depsgraph_get()
    page = found[offset : offset + limit]
    check = params.get("check")
    if check not in (None, "mesh", "final"):
        raise ToolError("check is 'mesh' or, with modifiers applied, 'final'")
    entries, body = [], []
    for obj in page:
        entry = _object_entry(obj, graph)
        if check and obj.type == "MESH":
            entry["mesh"] = _arrays(obj.evaluated_get(graph).data if check == "final" else obj.data, body)
            yield
        entries.append(entry)
    active = bpy.context.view_layer.objects.active
    units = current.unit_settings
    result = {
        "scene": current.name,
        "mode": bpy.context.mode,
        "active": active.name if active else None,
        "selected": [obj.name for obj in bpy.context.view_layer.objects if obj.select_get()][:20],
        "frame": [current.frame_start, current.frame_current, current.frame_end],
        "fps": number(current.render.fps / current.render.fps_base),
        "engine": current.render.engine,
        "resolution": [current.render.resolution_x, current.render.resolution_y],
        "camera": current.camera.name if current.camera else None,
        "units": f"{units.system}, 1 unit = {number(units.scale_length)} m",
        "collections": bpy.data.collections.keys()[:100],
        "matching": len(found),
        "objects": entries,
    }
    if offset + limit < len(found):
        result["next_offset"] = offset + limit
    return result, b"".join(body)


def read(job):
    """Values at one or more data paths."""
    paths = job.params.get("paths")
    if not isinstance(paths, list) or not paths:
        raise ToolError('paths must be a list such as ["scene.render.engine"]')
    limit, depth, offset = job.params.get("limit", 100), job.params.get("depth", 1), job.params.get("offset", 0)
    if not all(isinstance(item, int) and item >= 0 for item in (limit, offset)):
        raise ToolError("limit and offset are whole numbers from 0 up")
    out = {}
    for path in paths:
        try:
            value = get(path)
            if isinstance(value, bpy.types.bpy_struct):
                out[path] = {"is": label(value), **describe(value, limit, depth - 1)}
            else:
                out[path] = plain(value, limit, depth - 1, offset, f"paths [{path!r}]")
        except ToolError as exc:
            if len(paths) == 1:
                raise
            out[path] = {"error": str(exc)}
        yield
    return {"values": out}
