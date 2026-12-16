"""What this Blender can do: an index for the server to search, and details on request.

Everything comes from the running Blender, add-ons included, so it is never out of date.
"""

import bmesh
import bpy

from . import meshops
from .jobs import ToolError
from .values import nearest

MAX_CHOICES = 24


def _members(prop):
    return [item.identifier for item in prop.enum_items]


def _operator_words(rna):
    """Names of an operator's parameters and choices: sculpt.mesh_filter, for one, smooths as well."""
    words = []
    for prop in rna.properties:
        if prop.identifier != "rna_type" and not prop.is_hidden:
            words.append(prop.identifier)
            if prop.type == "ENUM":
                words += _members(prop)[:MAX_CHOICES]
    return " ".join(words)


def index(_job):
    """Rows of (kind, identifier, label, description, extra words)."""
    rows = []
    for category in dir(bpy.ops):
        module = getattr(bpy.ops, category)
        for name in dir(module):
            rna = getattr(module, name).get_rna_type()
            rows.append(("operator", f"{category}.{name}", rna.name, rna.description, _operator_words(rna)))
        yield
    for number, name in enumerate(dir(bpy.types)):
        rna = getattr(getattr(bpy.types, name), "bl_rna", None)
        if rna is None or "_OT_" in name or "_PT_" in name or "_MT_" in name or "_UL_" in name or "_HT_" in name:
            continue
        inherited = rna.base.properties.keys() if rna.base else ()
        words = " ".join(key for key in rna.properties.keys() if key not in inherited)
        kind = "node" if issubclass(getattr(bpy.types, name), bpy.types.Node) else "type"
        rows.append((kind, name, rna.name, rna.description, words))
        if number % 100 == 0:
            yield
    for kind, owner in (("modifier", bpy.types.Modifier), ("constraint", bpy.types.Constraint)):
        for item in owner.bl_rna.properties["type"].enum_items:
            rows.append((kind, item.identifier, item.name, item.description, ""))
    for name in meshops.OWN:
        rows.append(("mesh", name, name, meshops.OWN[name].__doc__ or "Delete elements", ""))
    for name in meshops.operator_names():
        rows.append(("mesh", name, name.replace("_", " "), "", " ".join(meshops.signature(name))))
    return {"rows": rows}


# --- details ----------------------------------------------------------------------


def _signature(prop, with_text=True):
    """One property on one line: type, default, range or choices, meaning."""
    kind = prop.type.lower()
    if prop.type == "POINTER":
        text = prop.fixed_type.identifier
    elif prop.type == "COLLECTION":
        text = f"collection of {prop.fixed_type.identifier}"
    elif prop.type == "ENUM":
        choices = _members(prop)
        shown = "|".join(choices[:MAX_CHOICES]) + ("|..." if len(choices) > MAX_CHOICES else "")
        default = sorted(prop.default_flag) if prop.is_enum_flag else prop.default
        text = f"{'set of ' if prop.is_enum_flag else ''}{shown or 'enum'} = {default}"
    elif getattr(prop, "is_array", False):
        text = f"{kind}[{prop.array_length}] = {[float(f'{value:.4g}') for value in prop.default_array][:4]}"
    elif prop.type in {"INT", "FLOAT"}:
        low, high = prop.hard_min, prop.hard_max
        bounds = f" ({low:g}..{high:g})" if abs(low) < 1e6 or abs(high) < 1e6 else ""
        text = f"{kind} = {prop.default:.4g}{bounds}" if prop.type == "FLOAT" else f"{kind} = {prop.default}{bounds}"
    else:
        text = f"{kind} = {prop.default!r}"
    if prop.subtype in {"ANGLE", "EULER"}:
        text += " radians"
    if with_text and prop.description:
        text += f" - {prop.description[:100]}"
    return text


def _properties(rna, skip=(), with_text=True):
    return {
        prop.identifier: _signature(prop, with_text)
        + (" (read only)" if prop.is_readonly and prop.type != "COLLECTION" else "")
        for prop in rna.properties
        if prop.identifier != "rna_type" and prop.identifier not in skip
    }


def _sample(prop):
    if prop.type == "ENUM":
        return sorted(prop.default_flag) if prop.is_enum_flag else prop.default
    if getattr(prop, "is_array", False):
        return [round(value, 4) if isinstance(value, float) else value for value in prop.default_array]
    if prop.type == "FLOAT":
        return float(f"{prop.default:.4g}")
    return getattr(prop, "default", None)


def _operator(name):
    category, _, item = name.partition(".")
    if category not in dir(bpy.ops) or item not in dir(getattr(bpy.ops, category)):
        raise ToolError(f"no operator {name!r}")
    rna = getattr(getattr(bpy.ops, category), item).get_rna_type()
    usable = [prop for prop in rna.properties if prop.identifier != "rna_type" and not prop.is_hidden]
    args = {prop.identifier: _sample(prop) for prop in usable[:3] if prop.type != "COLLECTION"}
    example = {"op": "op", "id": name, "args": args}
    if category in {"mesh", "uv"} and not item.startswith("primitive"):
        example |= {"target": "NAME", "mode": "EDIT", "elements": "all"}
    elif category in {"object", "transform", "sculpt", "pose"}:
        example["target"] = "NAME"
    parameters = {
        prop.identifier: _signature(prop)
        for prop in rna.properties
        if prop.identifier != "rna_type" and not prop.is_hidden
    }
    return {"description": rna.description, "parameters": parameters, "example": example}


def _where(rna):
    """A path that leads to data of this type."""
    for prop in bpy.data.bl_rna.properties:
        if prop.type == "COLLECTION" and prop.fixed_type == rna:
            return f'data.{prop.identifier}["NAME"]'
    return None


def _type(name):
    cls = getattr(bpy.types, name, None)
    if cls is None or not hasattr(cls, "bl_rna"):
        raise ToolError(f"no type {name!r}")
    rna = cls.bl_rna
    functions = {}
    for function in rna.functions:
        inputs = [
            item.identifier + ("" if item.is_required else "?") for item in function.parameters if not item.is_output
        ]
        functions[function.identifier] = f"({', '.join(inputs)}) {function.description[:80]}"
    common = bpy.types.ID.bl_rna.properties.keys() if issubclass(cls, bpy.types.ID) and name != "ID" else ()
    result = {
        "description": rna.description,
        "properties": _properties(rna, common, with_text=len(rna.properties) < 60),
        "functions": functions if name == "ID" or len(functions) < 60 else dict(list(functions.items())[-40:]),
    }
    if where := _where(rna):
        result["example"] = {"op": "set", "path": where, "props": {}}
    return result


NODE_TREES = ("ShaderNodeTree", "GeometryNodeTree", "CompositorNodeTree", "TextureNodeTree")


def _sockets(sockets):
    out = []
    for socket in sockets:
        prop = socket.bl_rna.properties.get("default_value")
        value = getattr(socket, "default_value", None) if prop and prop.type not in {"POINTER", "ENUM"} else None
        if prop and prop.type == "ENUM":
            value = socket.default_value
        if hasattr(value, "__len__") and not isinstance(value, str):
            value = [float(f"{part:.4g}") for part in value]
        elif isinstance(value, float):
            value = float(f"{value:.4g}")
        text = f"{socket.name}: {socket.type}" + ("" if value is None else f" = {value}")
        out.append(text if socket.enabled else text + " (depends on settings)")
    return out


def _node(name):
    for kind in NODE_TREES:
        tree = bpy.data.node_groups.new(".blender-mcp", kind)
        try:
            node = tree.nodes.new(name)
            return {
                "description": node.bl_rna.description,
                "tree": kind,
                "properties": _properties(node.bl_rna, bpy.types.Node.bl_rna.properties.keys()),
                "inputs": _sockets(node.inputs),
                "outputs": _sockets(node.outputs),
                "example": {"op": "nodes", "tree": "PLACE", "nodes": {"n1": {"type": name, "inputs": {}}}, "links": []},
            }
        except RuntimeError:
            continue  # this node belongs into another kind of tree
        finally:
            bpy.data.node_groups.remove(tree)
    raise ToolError(f"{name!r} cannot be created in a node tree")


def _stacked(name, collection, example):
    """Modifiers and constraints show their real properties only once they exist."""
    mesh = bpy.data.meshes.new(".blender-mcp")
    obj = bpy.data.objects.new(".blender-mcp", mesh)
    try:
        if collection == "modifiers":
            made = obj.modifiers.new("x", name)
        else:
            made = obj.constraints.new(name)
        if made is None:  # only for other object types
            return {"description": "for objects that are not meshes", "example": example}
        base = bpy.types.Modifier if collection == "modifiers" else bpy.types.Constraint
        return {
            "description": made.bl_rna.description,
            "properties": _properties(made.bl_rna, base.bl_rna.properties.keys()),
            "example": example,
        }
    finally:
        bpy.data.objects.remove(obj)
        bpy.data.meshes.remove(mesh)


def _mesh(name):
    if name in meshops.OWN:
        function = meshops.OWN[name]
        names = function.__code__.co_varnames[2 : function.__code__.co_argcount]
        text = function.__doc__ or ""
    elif hasattr(bmesh.ops, name):
        names, text = meshops.signature(name), getattr(bmesh.ops, name).__doc__
    else:
        raise ToolError(f"no mesh operation {name!r}{nearest(name, meshops.operator_names())}")
    step = {"op": name, "on": {"faces": "all"}}
    return {"description": text, "parameters": list(names), "example": {"op": "bmesh", "target": "NAME", "do": [step]}}


DETAILS = {
    "operator": _operator,
    "type": _type,
    "node": _node,
    "mesh": _mesh,
    "modifier": lambda name: _stacked(name, "modifiers", {"op": "modifier", "target": "NAME", "type": name}),
    "constraint": lambda name: _stacked(
        name, "constraints", {"op": "call", "path": 'data.objects["NAME"].constraints.new', "args": [name], "as": "c"}
    ),
}


def details(job):
    """Parameters, choices and a ready example for one entry of the index."""
    kind, name = job.params.get("kind"), job.params.get("id")
    if kind not in DETAILS:
        raise ToolError(f"kind must be one of {', '.join(DETAILS)}")
    return {"kind": kind, "id": name, **DETAILS[kind](name)}
