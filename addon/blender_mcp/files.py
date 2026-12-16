"""Opening, saving, importing and exporting."""

import os

import bpy

from . import jobs
from .jobs import ToolError
from .steps import redraw, run_in_editor, summary
from .values import targets


def _gltf(path, **options):
    kind = "GLB" if path.lower().endswith(".glb") else "GLTF_SEPARATE"
    return bpy.ops.export_scene.gltf(filepath=path, export_format=kind, export_apply=True, **options)


# extension: (import, export, name of the exporter's "selected only" option)
FORMATS = {
    ".glb": (lambda p, **o: bpy.ops.import_scene.gltf(filepath=p, **o), _gltf, "use_selection"),
    ".gltf": (lambda p, **o: bpy.ops.import_scene.gltf(filepath=p, **o), _gltf, "use_selection"),
    ".fbx": (
        lambda p, **o: bpy.ops.wm.fbx_import(filepath=p, **o),
        lambda p, **o: bpy.ops.export_scene.fbx(filepath=p, **o),
        "use_selection",
    ),
    ".obj": (
        lambda p, **o: bpy.ops.wm.obj_import(filepath=p, **o),
        lambda p, **o: bpy.ops.wm.obj_export(filepath=p, **o),
        "export_selected_objects",
    ),
    ".stl": (
        lambda p, **o: bpy.ops.wm.stl_import(filepath=p, **o),
        lambda p, **o: bpy.ops.wm.stl_export(filepath=p, **o),
        "export_selected_objects",
    ),
    ".ply": (
        lambda p, **o: bpy.ops.wm.ply_import(filepath=p, **o),
        lambda p, **o: bpy.ops.wm.ply_export(filepath=p, **o),
        "export_selected_objects",
    ),
    ".usd": (
        lambda p, **o: bpy.ops.wm.usd_import(filepath=p, **o),
        lambda p, **o: bpy.ops.wm.usd_export(filepath=p, **o),
        "selected_objects_only",
    ),
    ".abc": (
        lambda p, **o: bpy.ops.wm.alembic_import(filepath=p, **o),
        lambda p, **o: bpy.ops.wm.alembic_export(filepath=p, **o),
        "selected",
    ),
    ".svg": (lambda p, **o: bpy.ops.import_curve.svg(filepath=p, **o), None, None),
    ".bvh": (
        lambda p, **o: bpy.ops.import_anim.bvh(filepath=p, **o),
        lambda p, **o: bpy.ops.export_anim.bvh(filepath=p, **o),
        None,
    ),
}
FORMATS[".usdc"] = FORMATS[".usda"] = FORMATS[".usdz"] = FORMATS[".usd"]


def _format(path):
    extension = os.path.splitext(path)[1].lower()
    if extension not in FORMATS:
        raise ToolError(f"unknown file type {extension or path!r}; known: {', '.join(FORMATS)}")
    return FORMATS[extension]


def _path(params):
    path = params.get("path")
    if not isinstance(path, str) or not path:
        raise ToolError("path is missing")
    return os.path.abspath(bpy.path.abspath(os.path.expanduser(path)))


def _run(function):
    """Run a file operator and turn its report into an error message."""
    try:
        status = run_in_editor("VIEW_3D", function)
    except (RuntimeError, TypeError) as exc:
        raise ToolError(str(exc).removeprefix("Error: ").strip()) from None
    if "FINISHED" not in status:
        raise ToolError("Blender did not finish the operation")


def _import(params):
    path = _path(params)
    if not os.path.isfile(path):
        raise ToolError(f"no file at {path}")
    reader = _format(path)[0]
    before = set(bpy.data.objects)
    _run(lambda: reader(path, **params.get("options") or {}))
    made = [obj for obj in bpy.data.objects if obj not in before]
    bpy.context.view_layer.update()
    return {"path": path, "count": len(made), "objects": summary(made)}


def _export(params):
    path = _path(params)
    writer, selection_key = _format(path)[1:]
    if writer is None:
        raise ToolError(f"Blender cannot write {os.path.splitext(path)[1]} files")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    options = dict(params.get("options") or {})
    layer = bpy.context.view_layer
    before = [obj for obj in layer.objects if obj.select_get()]
    if params.get("target"):
        if selection_key is None:
            raise ToolError("this format always exports the active object; leave target out")
        chosen = targets(params["target"])
        for obj in layer.objects:
            obj.select_set(obj in chosen)
        options[selection_key] = True
    try:
        _run(lambda: writer(path, **options))
    finally:
        for obj in layer.objects:
            obj.select_set(obj in before)
    return {"path": path, "bytes": os.path.getsize(path)}


def _save(params, replace):
    current = bpy.data.filepath
    if not params.get("path"):
        if not current:
            raise ToolError("this scene has never been saved; give a path")
        if not replace:
            raise ToolError("saving over the open file needs the 'replace_file' tool")
        _run(lambda: bpy.ops.wm.save_mainfile())
    else:
        path = _path(params)
        path = path if path.lower().endswith(".blend") else path + ".blend"
        if os.path.exists(path) and not replace:
            raise ToolError(f"{path} exists; choose another name or use the 'replace_file' tool")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        _run(lambda: bpy.ops.wm.save_as_mainfile(filepath=path, copy=bool(params.get("copy"))))
        current = path
    return {"path": current, "bytes": os.path.getsize(current)}


def _append(params):
    """Bring data-blocks from another .blend file into this one."""
    path, kind, names = _path(params), params.get("kind", "objects"), params.get("names")
    if not os.path.isfile(path):
        raise ToolError(f"no file at {path}")
    with bpy.data.libraries.load(path, link=bool(params.get("link"))) as (source, wanted):
        available = getattr(source, kind, None)
        if available is None:
            raise ToolError(f"a .blend file has no {kind!r}; try objects, collections, materials or node_groups")
        available = list(available)
        if names is None:
            return {"path": path, "kind": kind, "available": available}
        missing = [name for name in names if name not in available]
        if missing:
            raise ToolError(f"not in the file: {', '.join(missing)}; it has {', '.join(available[:50])}")
        setattr(wanted, kind, names)
    made = [block for block in getattr(wanted, kind) if block]
    scene = bpy.context.scene.collection
    for block in made:
        if kind == "objects":
            scene.objects.link(block)
        elif kind == "collections":
            scene.children.link(block)
    return {"path": path, "added": [block.name for block in made]}


def file(job):
    """Everything that cannot destroy anything."""
    actions = {
        "import": _import,
        "export": lambda params: _export(params) if not os.path.exists(_path(params)) else _refuse(params),
        "save": lambda params: _save(params, replace=False),
        "append": _append,
    }
    return _dispatch(job, actions)


def _refuse(params):
    raise ToolError(f"{_path(params)} exists; choose another name or use the 'replace_file' tool")


def _nothing_may_run():
    """Blender ends running operators when it loads a file, in a context that they do not expect."""
    running = jobs.interactive_operators(everything=True)
    if running:
        raise ToolError(f"{running[0]} is still running in Blender; ask the user to finish it or to press Esc")


def _open(params):
    path = _path(params)
    if not os.path.isfile(path):
        raise ToolError(f"no file at {path}")
    _nothing_may_run()
    _run(lambda: bpy.ops.wm.open_mainfile(filepath=path))
    return {"path": path, "objects": len(bpy.data.objects)}


def _new(params):
    _nothing_may_run()
    _run(lambda: bpy.ops.wm.read_homefile(use_empty=bool(params.get("empty", True))))
    return {"path": None, "objects": len(bpy.data.objects)}


def replace_file(job):
    """Actions that overwrite a file or drop the open scene; the user is asked first."""
    actions = {"export": _export, "save": lambda params: _save(params, replace=True), "open": _open, "new": _new}
    return _dispatch(job, actions)


def _dispatch(job, actions):
    action = job.params.get("action")
    if action not in actions:
        raise ToolError(f"action must be one of {', '.join(actions)}")
    result = actions[action](job.params)
    redraw()
    return result


def undo(job):
    """Step back or forward in Blender's history, but only over the caller's own changes."""
    jobs.save_undo()
    params = job.params
    count, others = params.get("steps", 1), params.get("others", False)
    taken, given = (jobs.undone, jobs.history) if params.get("redo") else (jobs.history, jobs.undone)
    operator = bpy.ops.ed.redo if params.get("redo") else bpy.ops.ed.undo
    done, reason = [], None
    while len(done) < count:
        owner, label, mark = taken[-1] if taken else (None, "a change that was not made through this connection", None)
        if not others:
            if owner != job.client.owner:
                reason = f"the next step is {label!r}"
            elif not params.get("redo") and mark != jobs.users_last_action():
                reason = "the user has changed something in Blender since your last step"
            if reason:
                break
        try:
            if not operator.poll() or "FINISHED" not in operator():
                reason = "there is nothing more"
                break
        except RuntimeError:
            reason = "there is nothing more"
            break
        if taken:
            given.append(taken.pop())
        done.append(label)
    if given and done:  # going back does not count as work of the user
        given[-1] = (*given[-1][:2], jobs.users_last_action())
    redraw()
    if reason and not done:
        hint = "" if "nothing" in reason else "; ask the user, then repeat with others:true"
        raise ToolError(f"nothing was done: {reason}{hint}")
    result = {"redone" if params.get("redo") else "undone": done, "objects": len(bpy.data.objects)}
    if reason:
        result["stopped"] = reason
    return result
