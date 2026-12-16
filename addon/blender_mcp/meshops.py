"""Steps that edit the vertices, edges and faces of a mesh.

A model cannot know element numbers, so elements are chosen by what they are: faces that
look up, edges sharper than 30 degrees, everything inside a box.
"""

import math
import re

import bmesh
import bpy
from mathutils import Matrix, Vector

from .jobs import ToolError
from .objects import step, vector
from .values import nearest, targets

KINDS = ("verts", "edges", "faces")
FILTERS = {"normal", "angle", "min", "max", "sharp", "along", "boundary", "material", "sides", "nearest"}


def _center(element):
    if isinstance(element, bmesh.types.BMVert):
        return element.co
    if isinstance(element, bmesh.types.BMEdge):
        return (element.verts[0].co + element.verts[1].co) / 2
    return element.calc_center_median()


def _on_boundary(element):
    if isinstance(element, bmesh.types.BMFace):
        return any(edge.is_boundary for edge in element.edges)
    return element.is_boundary


def _tests(query, kind):
    """One test per filter in the query; an element must pass all of them."""
    unknown = next((key for key in query if key not in FILTERS), None)
    if unknown:
        raise ToolError(f"no filter {unknown!r}{nearest(unknown, FILTERS)}; filters: {', '.join(sorted(FILTERS))}")
    limit = math.radians(query.get("angle", 30.0)) + 1e-4
    if "normal" in query:
        if kind == "edges":
            raise ToolError("normal works on faces and verts; for edges use sharp or along")
        wanted = vector(query["normal"], "normal")
        yield lambda element: element.normal.length > 0 and element.normal.angle(wanted) <= limit
    if "along" in query:
        if kind != "edges":
            raise ToolError("along works on edges")
        line = vector(query["along"], "along")

        def runs_along(edge):
            angle = (edge.verts[1].co - edge.verts[0].co).angle(line, math.pi)
            return min(angle, math.pi - angle) <= limit

        yield runs_along
    if "sharp" in query:
        if kind != "edges":
            raise ToolError("sharp works on edges")
        least = math.radians(query["sharp"])
        yield lambda edge: edge.calc_face_angle(0.0) >= least
    for key, passes in (("min", lambda value, bound: value >= bound), ("max", lambda value, bound: value <= bound)):
        if key in query:
            bounds = query[key]
            if not isinstance(bounds, list) or len(bounds) != 3:
                raise ToolError(f"{key} is [x, y, z]; use null for an axis that does not matter")
            slack = -1e-5 if key == "min" else 1e-5

            def inside(element, bounds=bounds, passes=passes, slack=slack):
                middle = _center(element)
                return all(b is None or passes(v, b + slack) for v, b in zip(middle, bounds))

            yield inside
    if "boundary" in query:
        yield lambda element: _on_boundary(element) == bool(query["boundary"])
    if "material" in query or "sides" in query:
        if kind != "faces":
            raise ToolError("material and sides work on faces")
        if "material" in query:
            yield lambda face: face.material_index == query["material"]
        if "sides" in query:
            yield lambda face: len(face.verts) == query["sides"]


def choose(bm, where, latest):
    """Elements for {"faces": QUERY}, with QUERY all, selected, new, numbers or filters."""
    if not isinstance(where, dict) or len(where) != 1 or next(iter(where)) not in KINDS:
        raise ToolError('choose elements with one of {"verts": ...}, {"edges": ...}, {"faces": ...}')
    kind, query = next(iter(where.items()))
    sequence = getattr(bm, kind)
    if query == "all":
        found = list(sequence)
    elif query == "selected":
        found = [element for element in sequence if element.select]
    elif query == "new":
        wanted = {"verts": bmesh.types.BMVert, "edges": bmesh.types.BMEdge, "faces": bmesh.types.BMFace}[kind]
        found = [element for element in latest if element.is_valid and isinstance(element, wanted)]
    elif isinstance(query, list):
        sequence.ensure_lookup_table()
        if any(not isinstance(index, int) or not 0 <= index < len(sequence) for index in query):
            raise ToolError(f"{kind} are numbered 0 to {len(sequence) - 1}")
        found = [sequence[index] for index in query]
    elif isinstance(query, dict):
        tests = list(_tests(query, kind))
        found = [element for element in sequence if all(test(element) for test in tests)]
        if "nearest" in query and found:
            point = vector(query["nearest"], "nearest")
            found = [min(found, key=lambda element: (_center(element) - point).length_squared)]
    else:
        raise ToolError(f'{kind}: use "all", "selected", "new", a list of numbers, or filters such as {{"sharp": 30}}')
    if not found:
        raise ToolError(f"no {kind} match {query!r}")
    return found


def _vertices(elements):
    if isinstance(elements[0], bmesh.types.BMVert):
        return elements
    return list({vertex for element in elements for vertex in element.verts})


def _matrix(scale, rotate, pivot):
    turn = Matrix.Identity(4)
    if rotate is not None:
        for angle, axis in zip(vector(rotate, "rotate"), "XYZ"):
            turn = Matrix.Rotation(math.radians(angle), 4, axis) @ turn
    size = vector(scale, "scale") if scale is not None else Vector((1, 1, 1))
    return Matrix.Translation(pivot) @ turn @ Matrix.Diagonal(size).to_4x4() @ Matrix.Translation(-pivot)


# --- operations that bmesh.ops has no single call for --------------------------------


def _transform(bm, on, by=None, scale=None, rotate=None, pivot=None):
    """Move, scale and turn elements around their middle or around `pivot`."""
    vertices = _vertices(on)
    if pivot is None:
        middle = sum((vertex.co for vertex in vertices), Vector()) / len(vertices)
    else:
        middle = vector(pivot, "pivot")
    if isinstance(by, (int, float)):
        normals = {vertex: vertex.normal.copy() for vertex in vertices}
        for vertex in vertices:
            vertex.co += normals[vertex] * by
        by = None
    matrix = _matrix(scale, rotate, middle)
    if by is not None:
        matrix = Matrix.Translation(vector(by, "by")) @ matrix
    bmesh.ops.transform(bm, matrix=matrix, verts=vertices)
    return on


def _extrude(bm, on, by=0.0, scale=None, rotate=None):
    """Pull faces or edges out: along their normal by a number, or by a vector."""
    if isinstance(on[0], bmesh.types.BMFace):
        normal = sum((face.normal * face.calc_area() for face in on), Vector())
        made = bmesh.ops.extrude_face_region(bm, geom=on)["geom"]
        bmesh.ops.delete(bm, geom=[face for face in on if face.is_valid], context="FACES_ONLY")
        top = [element for element in made if isinstance(element, bmesh.types.BMFace)]
    elif isinstance(on[0], bmesh.types.BMEdge):
        normal = sum((face.normal for edge in on for face in edge.link_faces), Vector())
        made = bmesh.ops.extrude_edge_only(bm, edges=on)["geom"]
        top = [element for element in made if isinstance(element, bmesh.types.BMEdge)]
    else:
        raise ToolError("extrude works on faces and edges")
    if isinstance(by, (int, float)):
        if normal.length == 0 and by:
            raise ToolError("these elements have no common normal; give 'by' as a vector")
        by = normal.normalized() * by
    _transform(bm, top, by=list(by), scale=scale, rotate=rotate)
    return top


def _inset(bm, on, thickness, depth=0.0, individual=False):
    """Draw a smaller copy of the faces inside them. Returns the inner faces."""
    if individual:
        bmesh.ops.inset_individual(bm, faces=on, thickness=thickness, depth=depth, use_even_offset=True)
    else:
        bmesh.ops.inset_region(bm, faces=on, thickness=thickness, depth=depth, use_boundary=True, use_even_offset=True)
    return on


def _delete(bm, on, keep_border=False):
    kind = type(on[0]).__name__
    context = {"BMVert": "VERTS", "BMEdge": "EDGES", "BMFace": "FACES_ONLY" if keep_border else "FACES"}[kind]
    bmesh.ops.delete(bm, geom=on, context=context)
    return []


EDGE_LAYERS = {"crease": "crease_edge", "bevel_weight": "bevel_weight_edge"}


def _mark(bm, on, crease=None, bevel_weight=None, seam=None, sharp=None, smooth=None, material=None, select=None):
    """Set attributes that modifiers, shading and unwrapping read."""
    values = {"crease": crease, "bevel_weight": bevel_weight}
    layers = {bm.edges.layers.float[EDGE_LAYERS[key]]: value for key, value in values.items() if value is not None}
    for element in on:
        if isinstance(element, bmesh.types.BMEdge):
            for layer, value in layers.items():
                element[layer] = value
            if seam is not None:
                element.seam = seam
            if sharp is not None:
                element.smooth = not sharp
        elif isinstance(element, bmesh.types.BMFace):
            if smooth is not None:
                element.smooth = smooth
            if material is not None:
                element.material_index = material
        if select is not None:
            element.select_set(select)
    return on


OWN = {
    "transform": _transform,
    "extrude": _extrude,
    "inset": _inset,
    "delete": _delete,
    "mark": _mark,
}


def signature(name):
    """Parameter names of a bmesh operator, taken from its documentation."""
    text = getattr(bmesh.ops, name).__doc__.partition("(")[2].partition("\n")[0]
    return re.findall(r"(\w+)=", text)


def _operator(bm, name, on, keys, latest):
    """Run any bmesh operator; `on` goes to whichever parameter takes the elements."""
    if name.startswith("_") or not hasattr(bmesh.ops, name):
        names = [*OWN, *(item for item in dir(bmesh.ops) if not item.startswith("_"))]
        raise ToolError(f"no mesh operation {name!r}{nearest(name, names)}")
    names = signature(name)
    if on is not None:
        kind = {"BMVert": "verts", "BMEdge": "edges", "BMFace": "faces"}[type(on[0]).__name__]
        place = next((key for key in (kind, "geom", "input") if key in names), None)
        if place is None:
            raise ToolError(f"{name} does not take {kind}; its parameters are {', '.join(names)}")
        keys[place] = on
    for key, value in keys.items():
        if key not in names:
            raise ToolError(f"{name} has no parameter {key!r}{nearest(key, names)}; it takes {', '.join(names)}")
        if isinstance(value, dict) and len(value) == 1 and next(iter(value)) in KINDS:
            keys[key] = choose(bm, value, latest)
    try:
        made = getattr(bmesh.ops, name)(bm, **keys) or {}
    except (TypeError, ValueError, RuntimeError) as exc:
        raise ToolError(f"{name}: {exc}") from None
    return [element for value in made.values() if isinstance(value, list) for element in value]


def perform(bm, operations):
    """Run a list of {"op": ..., "on": ..., ...}. Returns how many elements each one took."""
    latest, counts = [], []
    for index, operation in enumerate(operations):
        keys = dict(operation)
        name, where = keys.pop("op", None), keys.pop("on", None)
        try:
            if not isinstance(name, str):
                raise ToolError("'op' is missing")
            if name == "mark":
                # First, because a new layer moves all elements in memory.
                for layer in (EDGE_LAYERS[key] for key in EDGE_LAYERS if key in keys):
                    if layer not in bm.edges.layers.float:
                        bm.edges.layers.float.new(layer)
            on = None if where is None else choose(bm, where, latest)
            if name in OWN:
                if on is None:
                    raise ToolError("'on' is missing")
                names = OWN[name].__code__.co_varnames[2 : OWN[name].__code__.co_argcount]
                unknown = next((key for key in keys if key not in names), None)
                if unknown:
                    raise ToolError(f"no key {unknown!r}{nearest(unknown, names)}; it takes {', '.join(names)}")
                latest = OWN[name](bm, on, **keys)
            else:
                latest = _operator(bm, name, on, keys, latest)
        except ToolError as exc:
            raise ToolError(f"do[{index}] {name}: {exc}") from None
        bm.normal_update()
        counts.append(len(on) if on else 0)
    return counts


@step
def bmesh_(run, target, do):
    """Edit meshes with a list of operations, in the object's own coordinates."""
    results = []
    for obj in targets(target, "MESH"):
        editing = obj.mode == "EDIT"
        bm = bmesh.from_edit_mesh(obj.data) if editing else bmesh.new()
        try:
            if not editing:
                bm.from_mesh(obj.data)
            counts = perform(bm, do)
            size = (len(bm.verts), len(bm.faces))
            if editing:
                bmesh.update_edit_mesh(obj.data)
            else:
                bm.to_mesh(obj.data)
                obj.data.update()
        finally:
            if not editing:
                bm.free()
        run.touched.append(obj)
        results.append({"name": obj.name, "vertices": size[0], "faces": size[1], "matched": counts})
    return results[0] if len(results) == 1 else {"meshes": results}


@step
def shape_key(run, target, name, value=None, do=None):
    """Create or change a shape key. `do` may only move vertices, starting from the base shape."""
    obj = targets(target, "MESH")[0]
    if obj.data.shape_keys is None:
        obj.shape_key_add(name="Basis", from_mix=False)
    key = obj.data.shape_keys.key_blocks.get(name) or obj.shape_key_add(name=name, from_mix=False)
    if do:
        bm = bmesh.new()
        try:
            bm.from_mesh(obj.data)
            count = len(bm.verts)
            perform(bm, do)
            if len(bm.verts) != count:
                raise ToolError("a shape key keeps the number of vertices; use only transform and smooth_vert")
            key.data.foreach_set("co", [part for vertex in bm.verts for part in vertex.co])
        finally:
            bm.free()
    if value is not None:
        key.value = value
    obj.data.update()
    run.touched.append(obj)
    return {"name": obj.name, "shape_key": key.name}


@step
def weights(run, target, groups):
    """Fill vertex groups: {group: {"on": {"verts": ...}, "weight": 1.0}}."""
    obj = targets(target, "MESH")[0]
    counts = {}
    for name, entry in groups.items():
        bm = bmesh.new()
        try:
            bm.from_mesh(obj.data)
            chosen = [vertex.index for vertex in _vertices(choose(bm, entry.get("on", {"verts": "all"}), []))]
        finally:
            bm.free()
        group = obj.vertex_groups.get(name) or obj.vertex_groups.new(name=name)
        group.add(chosen, entry.get("weight", 1.0), "REPLACE")
        counts[name] = len(chosen)
    run.touched.append(obj)
    return {"name": obj.name, "weighted": counts}


def operator_names():
    return [name for name in dir(bmesh.ops) if not name.startswith("_")]


def mesh_report(obj):
    """What is wrong or unusual in a mesh, as a modeller would check it."""
    graph = bpy.context.evaluated_depsgraph_get()
    evaluated = obj.evaluated_get(graph)
    bm = bmesh.new()
    try:
        bm.from_mesh(obj.data)
        sides = [len(face.verts) for face in bm.faces]
        volume = bm.calc_volume(signed=True) if bm.faces else 0.0
        open_edges = sum(edge.is_boundary for edge in bm.edges)
        crossing = sum(len(edge.link_faces) > 2 for edge in bm.edges)
        report = {
            "vertices": len(bm.verts),
            "faces": len(sides),
            "triangles": sides.count(3),
            "quads": sides.count(4),
            "ngons": sum(count > 4 for count in sides),
            "open_edges": open_edges,
            "edges_with_3_or_more_faces": crossing,
            "loose_vertices": sum(not vertex.link_edges for vertex in bm.verts),
            "loose_edges": sum(edge.is_wire for edge in bm.edges),
            "flipped_neighbours": sum(len(edge.link_faces) == 2 and not edge.is_contiguous for edge in bm.edges),
            "empty_faces": sum(face.calc_area() < 1e-12 for face in bm.faces),
            "double_vertices": len(bmesh.ops.find_doubles(bm, verts=bm.verts[:], dist=1e-5)["targetmap"]),
            "inside_out": not open_edges and not crossing and volume < 0,
        }
    finally:
        bm.free()
    if evaluated.type == "MESH" and obj.modifiers:
        report["faces_with_modifiers"] = len(evaluated.data.polygons)
    return {key: value for key, value in report.items() if value or key in ("vertices", "faces")}
