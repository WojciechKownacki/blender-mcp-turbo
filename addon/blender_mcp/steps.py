"""The `run` method: executes a list of steps as one change."""

import difflib
import inspect
import os
import re

import bpy
import numpy as np
from bpy_extras import view3d_utils
from mathutils import Vector

from . import animate, jobs, meshops, objects, shading, values
from .jobs import ToolError
from .objects import STEPS, step
from .values import nearest, number, targets

SUMMARISED = 30  # objects whose final size is reported


class Run:
    """What steps share: results by name, the binary body, and what they have changed."""

    def __init__(self, job):
        self.job = job
        self.body = job.body
        self.refs = {}
        self.touched = []
        self.animated = False


# --- properties, functions and operators ---------------------------------------------

step(shading.material)
step(shading.world)
step(shading.nodes)
step(shading.scatter)
STEPS["keys"] = animate.keys


@step
def set_(run, path, value=None, props=None):
    """Set one property by path, or several of the thing at the path."""
    if props is None:
        values.assign_path(path, value, run.refs)
        return {"path": path, "value": values.plain(values.get(path, run.refs))}
    values.assign_all(values.get(path, run.refs, change=True), props)
    return {"path": path, "set": len(props)}


@step
def call(run, path, args=(), kwargs=None):
    """Call a function of any data, such as data.objects["Cube"].vertex_groups.new."""
    kwargs = kwargs or {}
    files = [item for item in (*args, *kwargs.values()) if isinstance(item, str)]
    if re.search(r"\.(save|save_render|write|unpack)$", path) and any(os.path.exists(item) for item in files):
        raise ToolError("that file exists; overwriting it needs the 'replace_file' or 'python' tool")
    result = values.call(path, args, kwargs, run.refs)
    run.result_object = result
    return {"result": values.plain(result)}


# Operators that run code, leave the open file, write over files or change the installation.
# All of `wm` is out: many of its operators evaluate their arguments as Python.
BLOCKED = re.compile(
    r"(wm|file|script|extensions|preferences|console|blendermcp)\."
    r"|\w+\.\w*preset|(import|export)_\w+\."
    r"|text\.(run_script|save|resolve)|image\.(save|external_edit)|render\.(render|opengl|play)"
    r"|ed\.(undo|redo)|asset\.bundle_install|sound\.(un)?pack"
    # These rearrange the user's window, and Blender crashes when some of them run from a timer.
    r"|workspace\.|screen\.(?!frame_|keyframe_|animation_)"
)
# Operators that even EXEC_DEFAULT leaves waiting for the mouse, and one that crashes without it:
# uv_circle_select_exec in Blender 5.3 reads a gesture that only the mouse creates.
INTERACTIVE = re.compile(r"view3d\.edit_mesh_extrude_|node\.translate_attach|uv\.select_circle")
INSTEAD = "use the tool made for it (file, replace_file, render, undo), or 'python', which asks the user first"

# Editors (by `ui_type`) that operators of a category expect. The rest runs in the 3D viewport.
EDITORS = {
    "node": "ShaderNodeTree",
    "uv": "UV",
    "image": "IMAGE_EDITOR",
    "sequencer": "SEQUENCE_EDITOR",
    "graph": "FCURVES",
    "action": "DOPESHEET",
    "nla": "NLA_EDITOR",
    "clip": "CLIP_EDITOR",
    "outliner": "OUTLINER",
    "text": "TEXT_EDITOR",
    "spreadsheet": "SPREADSHEET",
}


def find_operator(identifier):
    category, _, name = str(identifier).removeprefix("bpy.ops.").partition(".")
    module = getattr(bpy.ops, category, None)
    if not name or category not in dir(bpy.ops) or name not in dir(module):
        names = [f"{group}.{item}" for group in dir(bpy.ops) for item in dir(getattr(bpy.ops, group))]
        close = difflib.get_close_matches(str(identifier), names, n=3)
        raise ToolError(f"no operator {identifier!r}" + (f"; did you mean {', '.join(close)}?" if close else ""))
    return category, f"{category}.{name}", getattr(module, name)


def editor_context(kind):
    """Context of an open editor of this kind, or None."""
    for window in bpy.context.window_manager.windows:
        areas = [area for area in window.screen.areas if area.ui_type == kind]
        for area in sorted(areas, key=lambda area: -area.width * area.height):
            region = next((region for region in area.regions if region.type == "WINDOW"), None)
            return {"window": window, "area": area, "region": region}
    return None


def run_in_editor(kind, function):
    """Call `function` with an editor of this kind; one is borrowed for the moment if none is open."""
    context = editor_context(kind)
    if context is not None:
        with bpy.context.temp_override(**context):
            return function()
    windows = bpy.context.window_manager.windows
    if not windows:
        return function()
    area = max(windows[0].screen.areas, key=lambda area: area.width * area.height)
    before = area.ui_type
    try:
        area.ui_type = kind
    except TypeError:
        raise ToolError(f"no editor {kind!r}; use one of {', '.join(sorted(set(EDITORS.values())))}") from None
    if kind == "SEQUENCE_EDITOR" and windows[0].workspace.sequencer_scene is None:
        windows[0].workspace.sequencer_scene = bpy.context.scene
    try:
        region = next(region for region in area.regions if region.type == "WINDOW")
        with bpy.context.temp_override(window=windows[0], area=area, region=region):
            return function()
    finally:
        # An operator that waits for the mouse needs its editor, or Blender crashes when it ends.
        if not jobs.interactive_operators():
            area.ui_type = before


def _full_stroke(arguments):
    """The strokes of brush operators need where the mouse was; here a point may be just a `location`.

    The screen position is computed from the 3D viewport that the operator runs in. The other values
    that Blender asks for get the ones that a plain stroke has.
    """
    stroke = arguments.get("stroke")
    if not isinstance(stroke, list):
        return arguments
    space, region = bpy.context.space_data, bpy.context.region
    out = []
    for index, point in enumerate(stroke):
        if not isinstance(point, dict):
            out.append(point)
            continue
        point = dict(point)
        if "mouse" not in point:
            if "location" not in point or getattr(space, "type", None) != "VIEW_3D":
                raise ToolError(
                    f"stroke point {index} needs a 'mouse' position, or a 'location' and an open 3D viewport"
                )
            spot = view3d_utils.location_3d_to_region_2d(region, space.region_3d, Vector(point["location"]))
            if spot is None:
                raise ToolError(f"stroke point {index} lies behind the viewer")
            point["mouse"] = [spot.x, spot.y]
        defaults = {"name": "", "pressure": 1.0, "size": 50.0, "x_tilt": 0.0, "y_tilt": 0.0, "time": index * 0.02}
        point = {**defaults, "mouse_event": point["mouse"], "is_start": index == 0, **point}
        out.append(point)
    return {**arguments, "stroke": out}


@step
def op(run, id, args=None, target=None, active=None, mode=None, elements=None, editor=None):
    """Run any operator. It may first select objects, switch the mode and select mesh elements."""
    category, name, operator = find_operator(id)
    if BLOCKED.match(name):
        raise ToolError(f"{name} is not available in steps; {INSTEAD}")
    if INTERACTIVE.match(name):
        raise ToolError(f"{name} only works with the mouse; use a 'bmesh' step or another operator")
    properties = operator.get_rna_type().properties
    arguments = {}
    for key, value in (args or {}).items():
        prop = properties.get(key)
        if prop is None or key == "rna_type":
            names = [item for item in properties.keys() if item != "rna_type"]
            raise ToolError(f"{name} has no parameter {key!r}{nearest(key, names)}; it takes {', '.join(names)}")
        if category == "node" and key == "settings":  # evaluated as Python
            raise ToolError(f"{name} cannot take settings here; set the node's properties with a 'nodes' step")
        arguments[key] = values.convert(prop, value)
    if "move_strips_after_add" in properties:
        # Otherwise even EXEC_DEFAULT ends in an interactive drag (move_strips in sequencer_add.cc).
        arguments["move_strips_after_add"] = False
    path = arguments.get("filepath")
    if path and os.path.exists(bpy.path.abspath(path)) and "check_existing" in properties:
        raise ToolError(f"{path} exists; {INSTEAD}")

    layer = bpy.context.view_layer
    chosen = targets(target) if target is not None else []
    if active is not None:
        chosen_active = targets(active)[0]
    else:
        chosen_active = chosen[0] if chosen else None
    restore = None
    if chosen:
        if bpy.context.mode != "OBJECT" and layer.objects.active:
            bpy.ops.object.mode_set(mode="OBJECT")
        for obj in layer.objects:
            obj.select_set(obj in chosen)
    if chosen_active:
        layer.objects.active = chosen_active
    if mode and layer.objects.active is None:
        raise ToolError("mode needs a target")
    if mode and layer.objects.active.mode != mode.upper():
        restore = objects.in_mode(layer.objects.active, mode.upper())
    problem = None
    try:
        if elements is not None:
            _select_elements(elements)
        kind = editor or EDITORS.get(category, "VIEW_3D")
        status = run_in_editor(kind, lambda: operator("EXEC_DEFAULT", **_full_stroke(arguments)))
    except ToolError as exc:
        problem = str(exc)
    except RuntimeError as exc:
        problem = f"{name}: {str(exc).removeprefix('Error: ').strip()}"
        if "poll()" in problem:
            problem += f". Active object: {getattr(layer.objects.active, 'name', None)}, mode {bpy.context.mode}"
    waiting = jobs.interactive_operators()
    if waiting:  # and leaving the mode now would pull the data away under it
        raise ToolError(f"{name} waits for the mouse now ({waiting[0]}); ask the user to press Esc in Blender")
    if restore:
        restore()
    if problem:
        raise ToolError(problem)
    run.touched += [obj for obj in bpy.context.selected_objects if obj not in run.touched]
    result = {"operator": name, "status": next(iter(status), "FINISHED")}
    if layer.objects.active:
        result["active"] = layer.objects.active.name
    return result


# What a baked image holds that is not colour, and the socket of the material that takes the rest.
FLAT_BAKES = {"NORMAL", "ROUGHNESS", "AO", "SHADOW", "POSITION", "UV", "DISPLACEMENT"}
BAKE_SOCKETS = {"DIFFUSE": "Base Color", "ROUGHNESS": "Roughness", "EMIT": "Emission Color"}


@step
def bake(run, low, high=None, type="NORMAL", size=1024, image=None, samples=8, margin=8, cage_extrusion=0.03, use=True):
    """Bake what `high` looks like into an image on `low`, in one go.

    The image, the UV map and the image node that Blender asks for are made when they are missing,
    the render engine and its samples are put back, and with `use` the result is plugged into the
    material of `low`, a normal map through the node that it needs. Without `high` the object bakes itself.
    """
    target = targets(low)[0]
    if target.type != "MESH":
        raise ToolError(f"{target.name!r} is a {target.type} object; only a mesh can be baked to")
    sources = [obj for obj in targets(high) if obj != target] if high is not None else []
    type = type.upper()
    if not isinstance(size, int) or not 16 <= size <= 8192:
        raise ToolError("size is the side of the image in pixels, 16 to 8192")
    if not target.data.uv_layers:
        op(run, "uv.smart_project", target=target.name, mode="EDIT", elements="all", args={"island_margin": 0.01})
    name = image or f"{target.name}_{type.lower()}"
    picture = bpy.data.images.get(name) or bpy.data.images.new(name, size, size)
    if tuple(picture.size) != (size, size):
        picture.scale(size, size)
    picture.colorspace_settings.name = "Non-Color" if type in FLAT_BAKES else "sRGB"
    if not target.active_material:
        shading.set_material(target, {"name": f"{target.name}_baked"})
    tree = target.active_material.node_tree
    node = next((n for n in tree.nodes if n.bl_idname == "ShaderNodeTexImage" and n.image == picture), None)
    if node is None:
        node = tree.nodes.new("ShaderNodeTexImage")
        node.image = picture
        node.location = (-700, -300)
    for each in tree.nodes:
        each.select = each is node
    tree.nodes.active = node

    layer, scene = bpy.context.view_layer, bpy.context.scene
    if bpy.context.mode != "OBJECT" and layer.objects.active:
        bpy.ops.object.mode_set(mode="OBJECT")
    for obj in layer.objects:
        obj.select_set(obj == target or obj in sources)
    layer.objects.active = target
    options = {
        "type": type,
        "margin": margin,
        "use_selected_to_active": bool(sources),
        "cage_extrusion": cage_extrusion,
    }
    if type == "DIFFUSE":
        options["pass_filter"] = {"COLOR"}
    before = (scene.render.engine, scene.cycles.samples)
    scene.render.engine, scene.cycles.samples = "CYCLES", samples
    try:
        run_in_editor("VIEW_3D", lambda: bpy.ops.object.bake(**options))
    except RuntimeError as exc:
        raise ToolError(f"baking {type}: {str(exc).removeprefix('Error: ').strip()}") from None
    finally:
        scene.render.engine, scene.cycles.samples = before
    shader = shading.first_node(tree, "ShaderNodeBsdfPrincipled")
    if use and shader is not None and (type == "NORMAL" or type in BAKE_SOCKETS):
        if type == "NORMAL":
            bump = tree.nodes.new("ShaderNodeNormalMap")
            bump.location = (-350, -300)
            tree.links.new(node.outputs["Color"], bump.inputs["Color"])
            tree.links.new(bump.outputs["Normal"], shader.inputs["Normal"])
        else:
            tree.links.new(node.outputs["Color"], shader.inputs[BAKE_SOCKETS[type]])
    pixels = np.empty(len(picture.pixels), np.float32)
    picture.pixels.foreach_get(pixels)
    # Blender packs only what the image holds in its own memory, and a bake gets there when it is written.
    picture.pixels.foreach_set(pixels)
    picture.pack()
    return {
        "image": picture.name,
        "size": size,
        "type": type,
        "to": target.name,
        "from": [obj.name for obj in sources],
        "variation": number(float(pixels.std())),
    }


def _select_elements(elements):
    """Select mesh elements in edit mode by the same queries that 'bmesh' steps use."""
    obj = bpy.context.view_layer.objects.active
    if obj is None or obj.mode != "EDIT" or obj.type != "MESH":
        raise ToolError('elements needs a mesh and "mode": "EDIT"')
    import bmesh

    if elements == "all":
        elements = {"faces": "all"} if len(obj.data.polygons) else {"verts": "all"}
    bm = bmesh.from_edit_mesh(obj.data)
    chosen = meshops.choose(bm, elements, [])
    for sequence in (bm.faces, bm.edges, bm.verts):
        for element in sequence:
            element.select = False
    kind = next(iter(elements))
    bpy.context.tool_settings.mesh_select_mode = [kind == name for name in meshops.KINDS]
    bm.select_mode = {kind.removesuffix("s").upper()}
    for element in chosen:
        element.select_set(True)
    bm.select_flush_mode()
    bmesh.update_edit_mesh(obj.data)


# --- running -------------------------------------------------------------------------


def accepted_keys(function):
    """Names of the keys a step takes, and whether it takes others as well."""
    code = function.__code__
    return code.co_varnames[1 : code.co_argcount], bool(code.co_flags & inspect.CO_VARKEYWORDS)


def fill_in(value, refs):
    """Replace "$name" by the result of the step that was saved under that name."""
    if isinstance(value, str) and "$" in value:
        whole = re.fullmatch(r"\$(\w+)", value)
        if whole and whole[1] in refs:
            found = refs[whole[1]]
            return getattr(found, "name", found)
        return re.sub(r"\$\{(\w+)\}", lambda match: str(getattr(refs.get(match[1]), "name", match[0])), value)
    if isinstance(value, list):
        return [fill_in(item, refs) for item in value]
    if isinstance(value, dict):
        return {key: fill_in(item, refs) for key, item in value.items()}
    return value


def perform(run, entry):
    if not isinstance(entry, dict) or "op" not in entry:
        raise ToolError("a step is an object with the key 'op'")
    keys = fill_in(entry, run.refs) if run.refs else dict(entry)
    name, saved_as = keys.pop("op"), keys.pop("as", None)
    function = STEPS.get(name)
    if function is None:
        raise ToolError(f"no step {name!r}{nearest(name, STEPS)}; the steps are {', '.join(sorted(STEPS))}")
    names, open_ended = accepted_keys(function)
    unknown = next((key for key in keys if key not in names), None)
    if unknown and not open_ended:
        raise ToolError(f"unknown key {unknown!r}{nearest(unknown, names)}; {name} takes {', '.join(names)}")
    run.result_object = None
    try:
        result = function(run, **keys)
    except TypeError as exc:
        if "required" in str(exc) and function.__name__ in str(exc):
            raise ToolError(str(exc).partition("() ")[2]) from None
        raise
    if saved_as:
        made = result.get("name") or next(iter(result.get("names", ())), None)
        run.refs[saved_as] = run.result_object if run.result_object is not None else bpy.data.objects.get(made, made)
    return result


def bounds(obj, graph):
    """Lowest and highest corner in the world, modifiers included, or None for lights and cameras."""
    evaluated = obj.evaluated_get(graph)
    # The evaluated copy of a curve only has the box of its control points, each as a ball of radius 1.
    box = obj.bound_box if isinstance(obj.data, bpy.types.Curve) else evaluated.bound_box
    corners = [evaluated.matrix_world @ Vector(corner) for corner in box]
    low = Vector(map(min, zip(*corners)))
    high = Vector(map(max, zip(*corners)))
    return (low, high) if (high - low).length > 0 else None


def summary(touched):
    """Where the changed objects ended up, so that nobody has to ask."""
    graph = bpy.context.evaluated_depsgraph_get()
    out = []
    for obj in touched[:SUMMARISED]:
        entry = {"name": obj.name}
        found = bounds(obj, graph)
        if found:
            entry["min"], entry["max"] = ([number(part) for part in corner] for corner in found)
        else:
            entry["location"] = [number(part) for part in obj.matrix_world.translation]
        out.append(entry)
    if len(touched) > SUMMARISED:
        out.append({"more": len(touched) - SUMMARISED})
    return out


def _alive(obj):
    try:
        return obj.name in bpy.data.objects
    except ReferenceError:
        return False


def redraw():
    for window in bpy.context.window_manager.windows:
        for area in window.screen.areas:
            area.tag_redraw()


def _evaluate(context):
    """Bring the scene up to date, once for all steps: in a large one this costs more than the steps."""
    if context.animated:  # only a change of the frame makes Blender read the keyframes
        bpy.context.scene.frame_set(bpy.context.scene.frame_current)
    bpy.context.view_layer.update()
    redraw()


def run(job):
    entries = job.params.get("steps")
    if not isinstance(entries, list) or not entries:
        raise ToolError("steps must be a list with at least one step")
    context, results, epoch = Run(job), [], jobs.epoch
    evaluated = False
    try:
        for index, entry in enumerate(entries):
            if epoch != jobs.epoch:  # everything this run remembers points at freed memory now
                message = "undo was used or a file was opened meanwhile; look at the scene first"
                raise ToolError(message, completed=index)
            try:
                results.append(perform(context, entry))
            except Exception as exc:
                expected = isinstance(exc, (ToolError, RuntimeError))
                message = str(exc) if expected else f"{type(exc).__name__}: {exc}"
                name = entry.get("op") if isinstance(entry, dict) else None
                message = f"step {index} ({name}): {message}"
                raise ToolError(message, step=index, completed=index, results=results) from exc
            job.progress = (index + 1, len(entries))
            yield
        # Blender evaluates what the last steps made as soon as it gets control, and that is the
        # one long wait of a big request. Here it is not made longer by steps that run right before it.
        yield
        _evaluate(context)
        evaluated = True
        yield
    finally:  # also when a step fails or the client gives up halfway
        if not evaluated:
            _evaluate(context)
    if epoch != jobs.epoch:
        return {"results": results, "objects": []}
    touched = list(dict.fromkeys(filter(_alive, context.touched)))
    return {"results": results, "objects": summary(touched)}
