"""Reaches any Blender data by path, and converts values between JSON and RNA.

Paths read like Python: data.objects["Cube"].modifiers[0].levels, scene.render.fps.
They are parsed here and never evaluated, and they only lead to RNA data, so a path
cannot run code.
"""

import difflib
import fnmatch
import re

import bpy
import mathutils
from idprop.types import IDPropertyArray, IDPropertyGroup

from .jobs import ToolError

ROOTS = {
    "data": lambda: bpy.data,
    "scene": lambda: bpy.context.scene,
    "view_layer": lambda: bpy.context.view_layer,
    "context": lambda: bpy.context,
    "preferences": lambda: bpy.context.preferences,
    "window_manager": lambda: bpy.context.window_manager,
}

_STEP = re.compile(r"""\s*(?:\.?\s*([A-Za-z_]\w*)|\[\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|(-?\d+))\s*\])""")

# bpy_struct methods that are not listed in RNA but are safe and useful to call.
EXTRA_METHODS = {
    "keyframe_insert",
    "keyframe_delete",
    "driver_add",
    "driver_remove",
    "property_unset",
}


def nearest(name, options):
    """'; did you mean ...' for an error message, or ''."""
    close = difflib.get_close_matches(str(name), [str(option) for option in options], n=3, cutoff=0.5)
    return f"; did you mean {', '.join(map(repr, close))}?" if close else ""


def find(collection, name, what):
    """An item of a named collection, or an error that helps."""
    item = collection.get(str(name))
    if item is None:
        raise ToolError(f"no {what} named {name!r}{nearest(name, collection.keys())}")
    return item


def targets(target, kind=None):
    """Objects by name, by list of names, by pattern such as 'Leg*', or 'selected'."""
    if isinstance(target, (list, tuple)):
        found = list(dict.fromkeys(obj for item in target for obj in targets(item)))
    elif target == "selected":
        found = [obj for obj in bpy.context.view_layer.objects if obj.select_get()]
    elif not isinstance(target, str) or not target:
        raise ToolError("target must be an object name, a list of names, a pattern like 'Leg*' or 'selected'")
    elif target in bpy.data.objects:
        found = [bpy.data.objects[target]]
    elif any(sign in target for sign in "*?"):
        found = [obj for obj in bpy.context.scene.objects if fnmatch.fnmatchcase(obj.name, target)]
    else:
        raise ToolError(f"no object named {target!r}{nearest(target, bpy.data.objects.keys())}")
    if not found:
        raise ToolError(f"{target!r} matches no object")
    if kind:
        wrong = next((obj for obj in found if obj.type != kind), None)
        if wrong:
            raise ToolError(f"{wrong.name!r} is a {wrong.type} object, this needs {kind}")
    return found


# --- paths ------------------------------------------------------------------------


def parse(path, relative=False):
    """Split a path into (is_attribute, key) steps. Only a relative one may start with [...]."""
    if not isinstance(path, str) or not path.strip():
        raise ToolError('a path is a text such as data.objects["Cube"].location')
    text = path.strip().removeprefix("bpy.")
    steps, position = [], 0
    while position < len(text):
        match = _STEP.match(text, position)
        starts = text[position:].lstrip()[:1]
        misplaced = starts == "." or (starts == "[" and not relative) if position == 0 else starts not in (".", "[")
        if match is None or misplaced:
            raise ToolError(f"cannot read the path {path!r} at {text[position:]!r}")
        position = match.end()
        name, double, single, number = match.groups()
        if name is not None:
            steps.append((True, name))
        elif number is not None:
            steps.append((False, int(number)))
        else:
            steps.append((False, re.sub(r"\\(.)", r"\1", double if double is not None else single)))
    return steps


# What a path may walk through. Anything else, such as a Python object, ends it.
DATA = (
    bpy.types.bpy_struct,
    bpy.types.bpy_prop_collection,
    bpy.types.bpy_prop_array,
    mathutils.Vector,
    mathutils.Matrix,
    mathutils.Euler,
    mathutils.Quaternion,
    mathutils.Color,
    IDPropertyGroup,
    IDPropertyArray,
    list,
)


# Attributes of vectors, colours and matrices that a path may name.
PARTS = {"x", "y", "z", "w", "r", "g", "b", "translation"}


def member_names(owner):
    if isinstance(owner, bpy.types.Context):
        return [name for name in dir(owner) if not name.startswith("_")]
    rna = getattr(owner, "bl_rna", None)
    return [prop.identifier for prop in rna.properties if prop.identifier != "rna_type"] if rna else []


def is_hidden(owner, name):
    """Passwords and access tokens are not for the model."""
    return getattr(owner.bl_rna.properties.get(name), "subtype", None) == "PASSWORD"


def child(owner, is_attribute, key):
    if not isinstance(owner, DATA):
        raise ToolError(f"there is nothing below {owner!r}, so {key!r} cannot be reached")
    if not is_attribute:
        try:
            return owner[key]
        except (KeyError, IndexError):
            names = owner.keys() if hasattr(owner, "keys") else range(len(owner))
            raise ToolError(f"nothing at [{key!r}]{nearest(key, names)}") from None
        except TypeError:
            raise ToolError(f"{type(owner).__name__} has no items") from None
    names = member_names(owner)
    part = key in PARTS and not isinstance(owner, (bpy.types.bpy_struct, bpy.types.bpy_prop_collection))
    if key not in names and not (part and hasattr(owner, key)):
        raise ToolError(f"{type(owner).__name__} has no property {key!r}{nearest(key, names)}")
    if key in names and is_hidden(owner, key):
        raise ToolError(f"{key} is private")
    return getattr(owner, key)


# Blender saves these for the user, beyond the open file.
USER_SETTINGS = (bpy.types.Preferences, bpy.types.KeyConfigurations)


def follow(steps, refs=None, change=False):
    """Walk parsed steps. The first one names a root or a result of an earlier step."""
    _, name = steps[0]
    if refs and name in refs:
        value = refs[name]
    elif name in ROOTS:
        value = ROOTS[name]()
    else:
        raise ToolError(f"a path starts with one of {', '.join(ROOTS)}, not {name!r}")
    path = [value]
    for is_attribute, key in steps[1:]:
        path.append(child(path[-1], is_attribute, key))
    if change and any(isinstance(item, USER_SETTINGS) for item in path):
        raise ToolError("preferences and shortcuts belong to the user; the 'python' tool asks before changing them")
    return path[-1]


def get(path, refs=None, change=False):
    return follow(parse(path), refs, change)


def owner_and_key(path, refs=None):
    """What has to be changed or called at the end of a path."""
    steps = parse(path)
    if len(steps) < 2:
        raise ToolError(f"{path!r} must name a property of something")
    return follow(steps[:-1], refs, change=True), steps[-1]


# --- writing ----------------------------------------------------------------------


def _collections_by_type():
    return {
        prop.fixed_type.identifier: prop.identifier for prop in bpy.data.bl_rna.properties if prop.type == "COLLECTION"
    }


def data_block(name, type_name):
    """Find a data-block by name among those that fit an RNA pointer type."""
    for block_type, collection in _collections_by_type().items():
        cls = getattr(bpy.types, block_type, None)
        wanted = getattr(bpy.types, type_name, None)
        if cls is None or wanted is None or not issubclass(cls, wanted):
            continue
        found = getattr(bpy.data, collection).get(name)
        if found is not None:
            return found
    names = getattr(bpy.data, _collections_by_type().get(type_name, "objects")).keys()
    raise ToolError(f"no {type_name} named {name!r}{nearest(name, names)}")


def color(value, size=4):
    """A linear colour from numbers or from '#rrggbb', which is sRGB like everywhere else."""
    if isinstance(value, str):
        digits = value.removeprefix("#")
        if len(digits) not in (6, 8) or not re.fullmatch(r"[0-9a-fA-F]+", digits):
            raise ToolError(f"a colour is [r, g, b] or '#rrggbb', not {value!r}")
        parts = [int(digits[i : i + 2], 16) / 255 for i in range(0, len(digits), 2)]
        linear = [part / 12.92 if part <= 0.04045 else ((part + 0.055) / 1.055) ** 2.4 for part in parts[:3]]
        value = linear + parts[3:]
    if not isinstance(value, (list, tuple)) or len(value) not in (3, 4):
        raise ToolError(f"a colour is [r, g, b] or '#rrggbb', not {value!r}")
    numbers = [float(part) for part in value]
    return (numbers + [1.0])[:size]


def pointed_at(prop, value, owner):
    """What a pointer should refer to: a data-block by name, or an item of the owner, or a path."""
    kind = getattr(bpy.types, prop.fixed_type.identifier, None)
    if kind is not None and issubclass(kind, bpy.types.ID):
        return data_block(value, prop.fixed_type.identifier)
    if isinstance(owner, bpy.types.bpy_prop_collection):
        return find(owner, value, prop.fixed_type.identifier)
    return get(value)


def convert(prop, value, owner=None):
    """Turn a JSON value into what the RNA property or parameter `prop` takes."""
    if prop.type == "POINTER":
        if value == "":
            return None
        return pointed_at(prop, value, owner) if isinstance(value, str) else value
    if prop.type == "ENUM":
        return set(value) if prop.is_enum_flag and isinstance(value, (list, tuple)) else value
    if prop.type == "FLOAT" and prop.is_array and isinstance(value, str):
        return color(value, prop.array_length)
    if prop.type == "INT" and isinstance(value, float) and value.is_integer():
        return int(value)
    return value


def assign(owner, key, value):
    """Set one property, with the conversions and the error messages a person would want."""
    rna = getattr(owner, "bl_rna", None)
    prop = rna.properties.get(key) if rna else None
    if prop is None:
        raise ToolError(f"{type(owner).__name__} has no property {key!r}{nearest(key, member_names(owner))}")
    if prop.type == "COLLECTION":
        raise ToolError(f"{key!r} is a collection; use a 'call' step to add or remove items")
    value = convert(prop, value, owner)
    if prop.type == "FLOAT" and prop.is_array and isinstance(value, (list, tuple)):
        current = getattr(owner, key)
        if len(value) == 3 and len(current) == 4 and prop.subtype.startswith("COLOR"):
            value = [*value, 1.0]
    try:
        setattr(owner, key, value)
    except AttributeError:
        raise ToolError(f"{type(owner).__name__}.{key} cannot be changed here") from None
    except (TypeError, ValueError) as exc:
        raise ToolError(f"{key}: {str(exc).removeprefix('bpy_struct: ')}") from None


def assign_path(path, value, refs=None):
    owner, (is_attribute, key) = owner_and_key(path, refs)
    if is_attribute:
        assign(owner, key, value)
    elif isinstance(key, int) and not isinstance(owner, (bpy.types.bpy_struct, bpy.types.bpy_prop_collection)):
        owner[key] = value  # one component of a vector or colour
    elif isinstance(owner, bpy.types.bpy_struct):
        owner[key] = value  # a custom property
    else:
        raise ToolError("an item of a collection cannot be replaced; set its properties instead")


def assign_below(owner, key, value):
    """Set one property. Dots reach into what the owner points at, such as data.energy."""
    steps = parse(key, relative=True)
    for is_attribute, name in steps[:-1]:
        owner = child(owner, is_attribute, name)
    is_attribute, name = steps[-1]
    if is_attribute:
        assign(owner, name, value)
    else:
        owner[name] = value


def assign_all(owner, values):
    """Set several properties in any order, also where one decides whether another exists."""
    waiting = list(values.items())
    while waiting:
        failed, problem = [], None
        for key, value in waiting:
            try:
                assign_below(owner, key, value)
            except ToolError as exc:
                failed.append((key, value))
                problem = problem or exc
        if len(failed) == len(waiting):
            raise problem
        waiting = failed


# --- calling ----------------------------------------------------------------------


def call(path, arguments, keywords, refs=None):
    """Call an RNA function, such as data.objects["Cube"].vertex_groups.new."""
    owner, (is_attribute, name) = owner_and_key(path, refs)
    rna = getattr(owner, "bl_rna", None)
    function = rna.functions.get(name) if rna and is_attribute else None
    if function is None and not (name in EXTRA_METHODS and isinstance(owner, bpy.types.bpy_struct)):
        names = [item.identifier for item in rna.functions] if rna else []
        raise ToolError(f"{type(owner).__name__} has no function {name!r}{nearest(name, names)}")
    if function is not None:
        # All by name, because some parameters cannot be given by position.
        by_name = {item.identifier: item for item in function.parameters if not item.is_output}
        if len(arguments) > len(by_name):
            raise ToolError(f"{name} takes {', '.join(by_name) or 'no arguments'}")
        keywords = {**dict(zip(by_name, arguments)), **keywords}
        for key in keywords:
            if key not in by_name:
                raise ToolError(f"{name} has no parameter {key!r}; it takes {', '.join(by_name) or 'none'}")
        keywords = {key: convert(by_name[key], value, owner) for key, value in keywords.items()}
        arguments = ()
    return getattr(owner, name)(*arguments, **keywords)


# --- reading ----------------------------------------------------------------------


def number(value):
    """Six digits are plenty to read, and short numbers save tokens."""
    return float(f"{value:.6g}")


def label(value):
    """How a struct is written inside a larger answer."""
    name = getattr(value, "name", None)
    return f"<{type(value).__name__} {name!r}>" if name else f"<{type(value).__name__}>"


def _page(items, shown, offset, count, where):
    """What comes back for a long list: its size, where this part starts, and how to get the next."""
    if not offset and count <= shown:
        return items
    end = offset + len(items)
    page = {"count": count, "from": offset, "items": items}
    if end < count:
        page["next_offset"] = end
        page["more"] = (
            f"{count - end} more: call inspect with {where} and offset {end}"
            if where
            else f"{count - end} more that are not shown"
        )
    return page


def plain(value, limit=100, depth=0, offset=0, where=None):
    """A JSON value for anything RNA returns. `depth` levels of structs are written out.

    A list or collection longer than `limit` comes as a page that starts at `offset`; `where` says
    in words how to ask for the next one.
    """
    if value is None or isinstance(value, (bool, int, str)):
        return value
    if isinstance(value, float):
        return number(value)
    if isinstance(value, bpy.types.bpy_struct):
        return describe(value, limit, depth - 1) if depth > 0 else label(value)
    if isinstance(value, bpy.types.bpy_prop_collection):
        part = value[offset : offset + limit]
        if depth <= 0:
            items = [getattr(item, "name", None) or label(item) for item in part]
        else:
            items = [plain(item, limit, depth - 1) for item in part]
        return _page(items, limit, offset, len(value), where)
    if isinstance(value, mathutils.Matrix):
        return [[number(part) for part in row] for row in value]
    if isinstance(value, (set, frozenset)):
        return sorted(value)
    if isinstance(value, dict):
        return {str(key): plain(item, limit, depth) for key, item in list(value.items())[:limit]}
    if isinstance(value, IDPropertyGroup):
        return plain(value.to_dict(), limit, depth)
    if hasattr(value, "__len__") and hasattr(value, "__getitem__"):
        items = [plain(item, limit, depth) for item in value[offset : offset + limit]]
        return _page(items, limit, offset, len(value), where)
    return str(value)


# Bookkeeping that every data-block carries; it would drown what matters.
BOOKKEEPING = set(bpy.types.ID.bl_rna.properties.keys()) - {"name", "library", "asset_data"}


def describe(struct, limit=100, depth=0):
    """Every property of a struct with its value."""
    out = {}
    skipped = BOOKKEEPING if isinstance(struct, bpy.types.ID) else ()
    for name in member_names(struct):
        if name in skipped or is_hidden(struct, name):
            continue
        try:
            out[name] = plain(getattr(struct, name), min(limit, 20), depth, where=f"the path of its '{name}'")
        except Exception as exc:  # some properties raise in some states
            out[name] = f"<unreadable: {exc}>"
    for name, value in struct.items() if hasattr(struct, "items") else ():
        out[f'["{name}"]'] = plain(value, limit)
    return out
