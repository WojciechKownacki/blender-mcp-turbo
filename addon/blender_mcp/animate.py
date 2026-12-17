"""The step that animates: keyframes on any property of anything."""

import math

import bpy
from bpy_extras import anim_utils

from .jobs import ToolError
from .values import assign, child, find, get, nearest, parse, targets

INTERPOLATIONS = bpy.types.Keyframe.bl_rna.properties["interpolation"].enum_items.keys()


def _curves(owner):
    """The F-curves of the action that animates this data-block."""
    channels = anim_utils.animdata_get_channelbag_for_assigned_slot(owner.id_data.animation_data)
    return channels.fcurves if channels else []


def _show(owner, name, curve, frame):
    """Give an animated property the value it has at this frame, as Blender will when it evaluates the scene."""
    current = getattr(owner, name)
    if isinstance(current, (bool, int, float)):
        setattr(owner, name, type(current)(curve.evaluate(frame)))
    elif not isinstance(current, (str, set)):
        current[curve.array_index] = type(current[curve.array_index])(curve.evaluate(frame))


def keys(run, keys, property, target=None, bone=None, path=None, interpolation="BEZIER", cyclic=False):
    """Insert [[frame, value], ...] on a property of objects, of a pose bone, or of any path."""
    if (target is None) == (path is None):
        raise ToolError("give either target or path")
    interpolation = interpolation.upper()
    if interpolation not in INTERPOLATIONS:
        raise ToolError(f"no interpolation {interpolation!r}{nearest(interpolation, INTERPOLATIONS)}")
    owners = targets(target) if target is not None else [get(path, run.refs, change=True)]
    if bone is not None:
        owners = [find(owner.pose.bones, bone, "bone") for owner in owners if owner.pose]
    degrees = property == "rotation"
    steps = parse("rotation_euler" if degrees else property)
    for owner in owners:
        for is_attribute, key in steps[:-1]:
            owner = child(owner, is_attribute, key)
        name = steps[-1][1]
        if degrees and owner.rotation_mode in {"QUATERNION", "AXIS_ANGLE"}:
            owner.rotation_mode = "XYZ"
        frames = set()
        for entry in keys:
            if not isinstance(entry, (list, tuple)) or len(entry) != 2:
                raise ToolError("keys is a list of [frame, value]")
            frame, value = entry
            assign(owner, name, [math.radians(angle) for angle in value] if degrees else value)
            if not owner.keyframe_insert(name, frame=frame):
                raise ToolError(f"{property!r} cannot be animated")
            frames.add(float(frame))
        data_path = owner.path_from_id(name) if owner != owner.id_data else name
        for curve in _curves(owner):
            if curve.data_path == data_path:
                for point in curve.keyframe_points:
                    if point.co.x in frames:
                        point.interpolation = interpolation
                if cyclic and not any(item.type == "CYCLES" for item in curve.modifiers):
                    curve.modifiers.new("CYCLES")
                curve.update()
                _show(owner, name, curve, bpy.context.scene.frame_current)
    run.animated = True
    return {"animated": len(owners), "keys": len(keys), "range": [min(k[0] for k in keys), max(k[0] for k in keys)]}
