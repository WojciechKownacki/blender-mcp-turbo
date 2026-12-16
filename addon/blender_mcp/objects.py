"""Steps that create, place, change and remove objects."""

import math

import bpy
import numpy as np
from mathutils import Matrix, Vector

from . import shading
from .jobs import ToolError
from .values import assign, assign_all, find, nearest, targets
from .values import color as to_color

STEPS = {}


def step(function):
    """Register a step. Its keyword parameters are the keys it accepts."""
    STEPS[function.__name__.rstrip("_")] = function
    return function


# --- placing ----------------------------------------------------------------------


def world_matrix(obj):
    """Where an object is, without waiting for Blender to evaluate the scene."""
    if obj.parent is None or obj.parent_type != "OBJECT":
        return obj.matrix_basis.copy() if obj.parent is None else obj.matrix_world.copy()
    return world_matrix(obj.parent) @ obj.matrix_parent_inverse @ obj.matrix_basis


def set_parent(obj, parent):
    """Attach without moving, like Blender's own 'Keep Transform'."""
    world = world_matrix(obj)
    ancestor = parent
    while ancestor is not None:
        if ancestor == obj:
            raise ToolError(f"{obj.name!r} cannot be attached to its own child {parent.name!r}")
        ancestor = ancestor.parent
    obj.parent = parent
    obj.parent_type = "OBJECT"
    obj.matrix_parent_inverse = world_matrix(parent).inverted_safe() if parent else Matrix.Identity(4)
    obj.matrix_basis = world


def collection_at(path):
    """A collection by name, or by path like 'Furniture/Chairs'. Missing ones are created."""
    parent = bpy.context.scene.collection
    for name in str(path).split("/"):
        found = bpy.data.collections.get(name)
        if found is None:
            found = bpy.data.collections.new(name)
            parent.children.link(found)
        parent = found
    return parent


def move_to_collection(obj, path):
    wanted = collection_at(path)
    for current in list(obj.users_collection):
        if current != wanted:
            current.objects.unlink(obj)
    if obj.name not in wanted.objects:
        wanted.objects.link(obj)


def vector(value, key, size=3):
    if isinstance(value, (int, float)) and key == "scale":
        return Vector([value] * size)
    if (
        not isinstance(value, (list, tuple))
        or len(value) != size
        or not all(isinstance(part, (int, float)) for part in value)
    ):
        raise ToolError(f"{key} must be {size} numbers, not {value!r}")
    return Vector(value)


def rotate(obj, degrees):
    if obj.rotation_mode in {"QUATERNION", "AXIS_ANGLE"}:
        obj.rotation_mode = "XYZ"
    obj.rotation_euler = [math.radians(angle) for angle in vector(degrees, "rotation")]


def aim(obj, at):
    """Turn a camera or light to a point or an object."""
    goal = world_matrix(targets(at)[0]).translation if isinstance(at, str) else vector(at, "look_at")
    place = world_matrix(obj)
    direction = goal - place.translation
    if direction.length < 1e-6:
        raise ToolError("look_at is the object's own position")
    turn = direction.to_track_quat("-Z", "Y").to_matrix().to_4x4()
    world = Matrix.Translation(place.translation) @ turn @ Matrix.Diagonal(place.to_scale()).to_4x4()
    if obj.parent:
        world = (world_matrix(obj.parent) @ obj.matrix_parent_inverse).inverted_safe() @ world
    obj.matrix_basis = world


def shade(mesh, angle):
    """True or 180 smooths everything, False nothing; other angles keep sharper edges hard."""
    if angle is False:
        mesh.shade_flat()
        return
    mesh.shade_smooth()
    if angle is not True and angle < 180:
        mesh.set_sharp_from_angle(angle=math.radians(angle))


def place(run, obj, options):
    """Apply the keys that every creating step shares. Returns all objects, copies included."""
    places = options.get("location") or [0, 0, 0]
    places = places if isinstance(places[0], (list, tuple)) else [places]
    obj.location = vector(places[0], "location")
    if "rotation" in options:
        rotate(obj, options["rotation"])
    if "scale" in options:
        obj.scale = vector(options["scale"], "scale")
    if options.get("parent"):
        set_parent(obj, targets(options["parent"])[0])
    if "collection" in options:
        move_to_collection(obj, options["collection"])
    if "material" in options:
        shading.set_material(obj, options["material"])
    if "smooth" in options and obj.type == "MESH":
        shade(obj.data, options["smooth"])
    for settings in options.get("modifiers", ()):
        modifier(run, target=obj.name, **settings)
    if "props" in options:
        assign_all(obj, options["props"])
    copies = []
    for point in places[1:]:
        copy = obj.copy()
        copy.location = vector(point, "location")
        if copy.parent:
            copy.matrix_basis = copy.matrix_parent_inverse.inverted_safe() @ copy.matrix_basis
        for owner in obj.users_collection:
            owner.objects.link(copy)
        copies.append(copy)
    run.touched += [obj, *copies]
    return [obj, *copies]


COMMON = {
    "location",
    "rotation",
    "scale",
    "parent",
    "collection",
    "material",
    "modifiers",
    "smooth",
    "props",
    "replace",
}


def create(run, name, data, options):
    """Make an object for `data`, or give new data to the object that `replace` points at."""
    unknown = next((key for key in options if key not in COMMON), None)
    if unknown:
        raise ToolError(f"unknown key {unknown!r}{nearest(unknown, COMMON)}; common keys: {', '.join(sorted(COMMON))}")
    options = dict(options)
    old = bpy.data.objects.get(name) if options.pop("replace", False) else None
    kind = data.bl_rna.identifier if data else None
    if old is not None and data is not None and old.data is not None and old.data.bl_rna.identifier == kind:
        previous = old.data
        if "material" not in options and hasattr(data, "materials"):
            for material in previous.materials:
                data.materials.append(material)
        old.data = data
        if previous.users == 0:
            previous_name = previous.name
            bpy.data.batch_remove([previous])
            data.name = previous_name
        options.setdefault("location", list(old.location))
        obj = old
    elif old is not None:
        raise ToolError(f"{name!r} exists and is a {old.type} object; delete it first")
    else:
        obj = bpy.data.objects.new(name, data)
        bpy.context.collection.objects.link(obj)
    made = place(run, obj, options)
    result = {"name": made[0].name} if len(made) == 1 else {"name": made[0].name, "names": [o.name for o in made]}
    if made[0].name != name:
        result["note"] = f"{name!r} was taken"
    return result


# --- creating ---------------------------------------------------------------------


@step
def mesh(run, data, shape, name=None, **options):
    """Finished arrays from the server; see `pack` in steps.rs for their order."""
    arrays, position = [], data["at"]
    for kind, count in (
        (np.float32, data["vertices"] * 3),
        # Blender copies arrays at once only if their type letter matches exactly, hence
        # the C types: int32 is spelled differently on Windows and costs a hundred times more.
        (np.intc, data["corners"]),
        (np.uintc, data["faces"]),
        (np.float32, data["uvs"] * 2),
        (np.intc, data["edges"] * 2),
    ):
        arrays.append(np.frombuffer(run.body, kind, count, position))
        position += count * 4
    vertices, corners, starts, uvs, edges = arrays

    name = name or shape.capitalize()
    made = bpy.data.meshes.new(name)
    made.vertices.add(data["vertices"])
    made.attributes["position"].data.foreach_set("vector", vertices)
    if data["edges"]:
        made.edges.add(data["edges"])
        made.attributes[".edge_verts"].data.foreach_set("value", edges)
    if data["faces"]:
        made.loops.add(data["corners"])
        made.attributes[".corner_vert"].data.foreach_set("value", corners)
        made.polygons.add(data["faces"])
        made.polygons.foreach_set("loop_start", starts)
        if data["uvs"]:
            layer = made.uv_layers.new(name="UVMap", do_init=False)
            layer.uv.foreach_set("vector", uvs)
    made.update(calc_edges=True)
    if data["smooth"] is not None and "smooth" not in options:
        shade(made, data["smooth"])
    result = create(run, name, made, options)
    return {**result, "vertices": data["vertices"], "faces": data["faces"]}


@step
def curve(
    run,
    points=None,
    splines=None,
    kind="BEZIER",
    closed=False,
    radius=0.0,
    resolution=12,
    extrude=0.0,
    flat=False,
    name="Curve",
    **options,
):
    """A curve with thickness. `flat` fills closed outlines, and inner ones become holes."""
    data = bpy.data.curves.new(name, "CURVE")
    data.dimensions = "2D" if flat else "3D"
    if flat:
        data.fill_mode = "BOTH"
    data.bevel_depth = radius
    data.bevel_resolution = 4
    data.use_fill_caps = not closed
    data.extrude = extrude
    data.resolution_u = resolution
    kind = kind.upper()
    if kind not in {"BEZIER", "POLY", "NURBS"}:
        raise ToolError("kind must be BEZIER, POLY or NURBS")
    for line in splines or [{"points": points}]:
        line = line if isinstance(line, dict) else {"points": line}
        places = line.get("points")
        if not places or len(places) < 2:
            raise ToolError("points needs at least 2 points")
        places = [vector([*point, 0.0][:3], "point") for point in places]
        spline = data.splines.new(kind)
        if kind == "BEZIER":
            spline.bezier_points.add(len(places) - 1)
            spline.bezier_points.foreach_set("co", [part for point in places for part in point])
            for point in spline.bezier_points:
                point.handle_left_type = point.handle_right_type = "AUTO"
        else:
            spline.points.add(len(places) - 1)
            spline.points.foreach_set("co", [part for point in places for part in (*point, 1.0)])
            if kind == "NURBS":
                spline.order_u = min(4, len(places))
                spline.use_endpoint_u = True
        spline.use_cyclic_u = line.get("closed", closed or flat)
        spline.use_smooth = True
    return create(run, name, data, options)


@step
def text(run, text, size=1.0, extrude=0.0, bevel=0.0, align="CENTER", font=None, name="Text", **options):
    data = bpy.data.curves.new(name, "FONT")
    data.body = text
    data.size = size
    data.extrude = extrude
    data.bevel_depth = bevel
    data.align_x = align.upper()
    data.align_y = "CENTER"
    if font:
        data.font = bpy.data.fonts.load(font, check_existing=True)
    return create(run, name, data, options)


@step
def light(run, type="AREA", power=None, color="#ffffff", size=None, look_at=None, data=None, name=None, **options):
    """Power is in watts, or in W/m2 for a sun, whose size is an angle in degrees."""
    kind = type.upper()
    if kind not in {"POINT", "SUN", "SPOT", "AREA"}:
        raise ToolError("type must be POINT, SUN, SPOT or AREA")
    name = name or kind.capitalize()
    made = bpy.data.lights.new(name, kind)
    made.energy = power if power is not None else (3.0 if kind == "SUN" else 500.0)
    made.color = to_color(color, 3)
    if size is not None:
        if kind == "SUN":
            made.angle = math.radians(size)
        elif kind == "AREA" and isinstance(size, (list, tuple)):
            made.shape = "RECTANGLE"
            made.size, made.size_y = size
        else:
            assign(made, "size" if kind == "AREA" else "shadow_soft_size", size)
    assign_all(made, data or {})
    result = create(run, name, made, options)
    if look_at is not None:
        aim(bpy.data.objects[result["name"]], look_at)
    return result


@step
def camera(run, lens=50.0, look_at=None, active=True, data=None, name="Camera", **options):
    made = bpy.data.cameras.new(name)
    made.lens = lens
    assign_all(made, data or {})
    result = create(run, name, made, options)
    obj = bpy.data.objects[result["name"]]
    if look_at is not None:
        aim(obj, look_at)
    if active:
        bpy.context.scene.camera = obj
    return result


@step
def empty(run, display="PLAIN_AXES", size=1.0, name="Empty", **options):
    result = create(run, name, None, options)
    obj = bpy.data.objects[result["name"]]
    assign(obj, "empty_display_type", display.upper())
    obj.empty_display_size = size
    return result


# Object types without a step of their own: the bpy.data collection and arguments that make them.
OTHER_TYPES = {
    "METABALL": ("metaballs",),
    "LATTICE": ("lattices",),
    "GREASEPENCIL": ("grease_pencils",),
    "SPEAKER": ("speakers",),
    "VOLUME": ("volumes",),
    "POINTCLOUD": ("pointclouds",),
    "CURVES": ("hair_curves",),
    "LIGHT_PROBE": ("lightprobes", "VOLUME"),
    "SURFACE": ("curves", "SURFACE"),
}


@step
def object_(run, type, data=None, name=None, **options):
    """Less common object types, created empty; fill them with 'call' and 'set' steps."""
    kind = type.upper()
    if kind not in OTHER_TYPES:
        raise ToolError(f"type must be one of {', '.join(OTHER_TYPES)}{nearest(kind, OTHER_TYPES)}")
    name = name or kind.capitalize()
    where, *arguments = OTHER_TYPES[kind]
    made = getattr(bpy.data, where).new(name, *arguments)
    assign_all(made, data or {})
    return create(run, name, made, options)


def in_mode(obj, mode):
    """Make an object active and switch its mode. Returns a function that restores both."""
    layer = bpy.context.view_layer
    before, before_mode = layer.objects.active, bpy.context.mode
    if before and before.mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")
    layer.objects.active = obj
    if obj.mode != mode:
        bpy.ops.object.mode_set(mode=mode)

    def restore():
        if obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        if before_mode == "OBJECT" and before is not None:
            layer.objects.active = before

    return restore


@step
def armature(run, bones, display="OCTAHEDRAL", name="Armature", **options):
    data = bpy.data.armatures.new(name)
    assign(data, "display_type", display.upper())
    result = create(run, name, data, options)
    obj = bpy.data.objects[result["name"]]
    restore = in_mode(obj, "EDIT")
    try:
        for bone in bones:
            unknown = set(bone) - {"name", "head", "tail", "parent", "connect", "roll"}
            if unknown or not {"name", "head", "tail"} <= set(bone):
                raise ToolError("a bone has name, head, tail and optionally parent, connect, roll (degrees)")
            made = data.edit_bones.new(bone["name"])
            made.head = vector(bone["head"], "head")
            made.tail = vector(bone["tail"], "tail")
            made.roll = math.radians(bone.get("roll", 0.0))
            if bone.get("parent"):
                made.parent = find(data.edit_bones, bone["parent"], "bone")
                made.use_connect = bone.get("connect", (made.head - made.parent.tail).length < 1e-5)
    finally:
        restore()
    return {**result, "bones": data.bones.keys()}


@step
def strokes(run, strokes, name="Strokes", target=None, layer="Lines", frame=None, **options):
    """Draw with a Grease Pencil object, a new one or `target`."""
    if target:
        obj = targets(target, "GREASEPENCIL")[0]
        result = {"name": obj.name}
    else:
        result = create(run, name, bpy.data.grease_pencils.new(name), options)
        obj = bpy.data.objects[result["name"]]
    if len(obj.data.materials) == 0:
        obj.data.materials.append(shading.stroke_material("Ink", "#101010"))
    frame = bpy.context.scene.frame_current if frame is None else frame
    sheet = obj.data.layers.get(layer) or obj.data.layers.new(layer)
    page = next((page for page in sheet.frames if page.frame_number == frame), None) or sheet.frames.new(frame)
    drawing = page.drawing
    first = len(drawing.strokes)
    drawing.add_strokes([len(stroke["points"]) for stroke in strokes])
    for stroke, made in zip(strokes, drawing.strokes[first:]):
        made.cyclic = stroke.get("closed", False)
        if "material" in stroke:
            made.material_index = obj.data.materials.find(stroke["material"])
        for place, point in zip(stroke["points"], made.points):
            point.position = vector(place, "point")
            point.radius = stroke.get("radius", 0.01)
    return {**result, "strokes": len(drawing.strokes)}


# --- changing ---------------------------------------------------------------------


def set_origin(obj, origin):
    """Move an object's origin without moving its shape."""
    if obj.data is None or not hasattr(obj.data, "transform"):
        raise ToolError(f"{obj.name!r} has no shape to move the origin in")
    if obj.data.users > 1:
        raise ToolError(f"{obj.name!r} shares its data with other objects; their shapes would move")
    corners = [Vector(corner) for corner in obj.bound_box]
    if origin in ("center", "bottom"):
        wanted = sum(corners, Vector()) / 8
        if origin == "bottom":
            wanted.z = min(corner.z for corner in corners)
    else:
        wanted = world_matrix(obj).inverted_safe() @ vector(origin, "origin")
    obj.data.transform(Matrix.Translation(-wanted))
    obj.matrix_basis = obj.matrix_basis @ Matrix.Translation(wanted)


def apply_to(obj, what):
    """Make modifiers or parts of the transform permanent."""
    if what == "modifiers":
        if obj.type not in {"MESH", "CURVE", "FONT", "SURFACE", "META"}:
            raise ToolError(f"modifiers of a {obj.type} object cannot be applied")
        graph = bpy.context.evaluated_depsgraph_get()
        made = bpy.data.meshes.new_from_object(obj.evaluated_get(graph), depsgraph=graph)
        if obj.type == "MESH":
            name, old = obj.data.name, obj.data
            obj.modifiers.clear()
            obj.data = made
            if old.users == 0:
                bpy.data.meshes.remove(old)
            made.name = name
            return obj
        mesh_obj = bpy.data.objects.new(obj.name, made)
        for owner in obj.users_collection:
            owner.objects.link(mesh_obj)
        mesh_obj.matrix_basis = world_matrix(obj)
        name = obj.name
        bpy.data.objects.remove(obj)
        mesh_obj.name = name
        return mesh_obj
    parts = {"location", "rotation", "scale"} if what == "transform" else {what}
    if not parts <= {"location", "rotation", "scale"}:
        raise ToolError("apply takes modifiers, transform, location, rotation or scale")
    if not hasattr(obj.data, "transform"):
        raise ToolError(f"{obj.name!r} has no shape to apply the transform to")
    if obj.data.users > 1:
        raise ToolError(f"{obj.name!r} shares its data with other objects; their shapes would change")
    location, rotation, scale = obj.matrix_basis.decompose()
    kept = Matrix.LocRotScale(
        None if "location" in parts else location,
        None if "rotation" in parts else rotation,
        None if "scale" in parts else scale,
    )
    obj.data.transform(kept.inverted_safe() @ obj.matrix_basis)
    if hasattr(obj.data, "update"):
        obj.data.update()
    obj.matrix_basis = kept
    return obj


@step
def edit(
    run,
    target,
    location=None,
    move=None,
    rotation=None,
    scale=None,
    look_at=None,
    parent=None,
    collection=None,
    material=None,
    smooth=None,
    origin=None,
    apply=None,
    hide=None,
    select=None,
    active=None,
    rename=None,
    props=None,
):
    found = targets(target)
    if rename and len(found) > 1:
        raise ToolError("rename needs a single object")
    for index, obj in enumerate(found):
        if location is not None:
            obj.location = vector(location, "location")
        if move is not None:
            obj.location += vector(move, "move")
        if rotation is not None:
            rotate(obj, rotation)
        if scale is not None:
            obj.scale = vector(scale, "scale")
        if parent is not None:
            set_parent(obj, targets(parent)[0] if parent else None)
        if look_at is not None:
            aim(obj, look_at)
        if collection is not None:
            move_to_collection(obj, collection)
        if material is not None:
            shading.set_material(obj, material)
        if smooth is not None:
            if obj.type != "MESH":
                raise ToolError(f"{obj.name!r} is a {obj.type} object; smooth works on meshes")
            shade(obj.data, smooth)
        if origin is not None:
            set_origin(obj, origin)
        for what in [apply] if isinstance(apply, str) else apply or ():
            obj = found[index] = apply_to(obj, what)
        if hide is not None:
            obj.hide_render = hide
            obj.hide_set(hide)
        if select is not None:
            obj.select_set(select)
        if active:
            bpy.context.view_layer.objects.active = obj
        if rename:
            obj.name = rename
        assign_all(obj, props or {})
    run.touched += found
    return {"names": [obj.name for obj in found]}


@step
def copy(run, target, name=None, location=None, offset=None, count=1, linked=True):
    """Copies at given places, or `count` copies that each move on by `offset`."""
    sources = targets(target)
    if (location is None) == (offset is None):
        raise ToolError("give either location or offset")
    if location is not None:
        places = location if isinstance(location[0], (list, tuple)) else [location]
        base = sources[0].location.copy()
        shifts = [vector(place, "location") - base for place in places]
    else:
        shifts = [vector(offset, "offset") * (index + 1) for index in range(count)]
    made = []
    for shift in shifts:
        twins = {}
        for source in sources:
            twin = twins[source] = source.copy()
            if not linked and source.data:
                twin.data = source.data.copy()
            if name:
                twin.name = name
            for owner in source.users_collection:
                owner.objects.link(twin)
        for source, twin in twins.items():
            if source.parent in twins:  # a copied part stays attached to the copied whole
                twin.parent = twins[source.parent]
                twin.matrix_parent_inverse = source.matrix_parent_inverse
            else:
                twin.location = source.location + shift
        made += twins.values()
    run.touched += made
    return {"names": [obj.name for obj in made]}


@step
def delete(run, target):
    found = targets(target)
    names = [obj.name for obj in found]
    data = {obj.data for obj in found if obj.data}
    run.touched = [obj for obj in run.touched if obj not in found]
    bpy.data.batch_remove(found)
    bpy.data.batch_remove([block for block in data if block.users == 0])
    return {"deleted": names}


@step
def join(run, target, name=None):
    """Merge meshes into the first one."""
    found = targets(target, "MESH")
    if len(found) < 2:
        raise ToolError("join needs at least two meshes")
    run.touched = [obj for obj in run.touched if obj not in found[1:]]
    with bpy.context.temp_override(active_object=found[0], object=found[0], selected_editable_objects=found):
        bpy.ops.object.join()
    if name:
        found[0].name = name
    run.touched.append(found[0])
    return {"name": found[0].name}


@step
def modifier(run, target, type=None, name=None, apply=False, remove=False, inputs=None, **settings):
    """Add a modifier, or change, apply or remove the one called `name`."""
    results = []
    for obj in targets(target):
        found = obj.modifiers.get(name) if name else None
        if found is None:
            if type is None:
                raise ToolError(
                    f"{obj.name!r} has no modifier {name!r}{nearest(name, obj.modifiers.keys())}; give type to add one"
                )
            kind = type.upper()
            kinds = bpy.types.Modifier.bl_rna.properties["type"].enum_items.keys()
            if kind not in kinds:
                raise ToolError(f"no modifier type {type!r}{nearest(kind, kinds)}")
            found = obj.modifiers.new(name or kind.replace("_", " ").title(), kind)
            if found is None:
                raise ToolError(f"a {obj.type} object cannot have a {kind} modifier")
        try:
            assign_all(found, settings)
            for key, value in (inputs or {}).items():
                shading.set_group_input(found, key, value)
        except ToolError:
            if type is not None:
                obj.modifiers.remove(found)
            raise
        result = {"object": obj.name, "modifier": found.name}
        if remove:
            obj.modifiers.remove(found)
        elif apply:
            apply_modifier(obj, found)
        run.touched.append(obj)
        results.append(result)
    return results[0] if len(results) == 1 else {"modifiers": results}


def apply_modifier(obj, found):
    if obj.data.users > 1:
        obj.data = obj.data.copy()
    with bpy.context.temp_override(object=obj, active_object=obj, selected_objects=[obj]):
        bpy.ops.object.modifier_apply(modifier=found.name)
