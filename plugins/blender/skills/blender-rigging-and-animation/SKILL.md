---
name: blender-rigging-and-animation
description: Bring models in the user's open Blender to life with the blender tools - keyframes, loops, drivers, shape keys, bones, weights, inverse kinematics, constraints and simple simulations.
---

# Rigging and animation

Angles in `keys` with `property: "rotation"` are degrees. All other properties use Blender's own units, so `rotation_euler` is in radians.

## Moving objects

```json
[
  {"op": "sphere", "name": "Ball", "radius": 0.2, "smooth": true},
  {"op": "keys", "target": "Ball", "property": "location", "keys": [[1, [0, 0, 1.5]], [13, [0, 0, 0.2]], [25, [0, 0, 1.5]]], "cyclic": true},
  {"op": "keys", "target": "Ball", "property": "scale", "keys": [[11, [1, 1, 1]], [13, [1.15, 1.15, 0.75]], [15, [1, 1, 1]]]},
  {"op": "set", "path": "scene", "props": {"frame_start": 1, "frame_end": 24}}
]
```

- `interpolation`: BEZIER (soft, default), LINEAR (machines, loops), CONSTANT (jumps), BOUNCE, ELASTIC, BACK.
- A seamless loop has the same first and last key, and the film ends one frame earlier.
- Anything can move: `{"op": "keys", "path": "data.lights[\"Key\"]", "property": "energy", "keys": [[1, 0], [24, 300]]}`.
- Turning around a hinge: put the origin there first with `edit` and `origin: [x, y, z]`.
- Check with `view` and `frame`, at the key frames and once between them.

## Bones

Model in a T or A pose, apply scale first, name sides `.L` and `.R`. Bones lie inside the limb with a slight bend at knees and elbows, so that inverse kinematics knows which way to fold.

```json
[
  {"op": "cylinder", "name": "Tentacle", "radius": 0.12, "radius_top": 0.04, "height": 2, "cuts": 24, "segments": 20, "location": [0, 0, 1], "smooth": true},
  {"op": "armature", "name": "Rig", "bones": [
    {"name": "root", "head": [0, 0, 0], "tail": [0, 0, 0.7]},
    {"name": "mid", "head": [0, 0, 0.7], "tail": [0, 0.02, 1.4], "parent": "root"},
    {"name": "tip", "head": [0, 0.02, 1.4], "tail": [0, 0, 2], "parent": "mid"},
    {"name": "goal", "head": [0, 0, 2], "tail": [0, 0.3, 2]}
  ]},
  {"op": "op", "id": "object.parent_set", "target": ["Tentacle", "Rig"], "active": "Rig", "args": {"type": "ARMATURE_AUTO"}},
  {"op": "call", "path": "data.objects[\"Rig\"].pose.bones[\"tip\"].constraints.new", "args": ["IK"], "as": "ik"},
  {"op": "set", "path": "ik", "props": {"target": "Rig", "subtarget": "goal", "chain_count": 3}},
  {"op": "keys", "target": "Rig", "bone": "goal", "property": "location", "keys": [[1, [0, 0, 0]], [20, [0.8, 0, -0.5]], [40, [0, 0, 0]]]}
]
```

Automatic weights need a closed mesh without doubles; run `scene` with `check: "mesh"` first. Correct them with `weights`, which takes the choices of the `bmesh` step. Rigid parts such as armour or wheels belong to one bone: parent them with `set` on `parent`, `parent_type: "BONE"` and `parent_bone`.

## Shape keys and drivers

```json
[
  {"op": "sphere", "name": "Cheek", "radius": 0.5, "quads": 12, "location": [2, 0, 0.5]},
  {"op": "shape_key", "target": "Cheek", "name": "Puff", "do": [{"op": "transform", "on": {"verts": {"nearest": [0, -0.5, 0]}}, "by": [0, -0.15, 0]}]},
  {"op": "keys", "path": "data.objects[\"Cheek\"].data.shape_keys.key_blocks[\"Puff\"]", "property": "value", "keys": [[1, 0], [12, 1], [24, 0]]}
]
```

A shape key only moves vertices. For a formula use a driver: `call` `driver_add` on the owner with the property and index, save it with `as`, then `set` its `driver.expression`, for example `"frame / 24"`.

## Simulations

Add CLOTH, COLLISION, SOFT_BODY or FLUID as modifiers and rigid bodies with `rigidbody.object_add`. Cloth, soft bodies, particle emitters, hair dynamics and fluid domains bake with the `bake` tool: a second Blender without a window does it from a copy of the scene, the window stays usable, and the result comes back as external caches (`bake` with `frames` [1, 120]); a fluid domain then replays from its folder when the timeline plays from the first frame. Rigid bodies still bake in the window, because Blender cannot move their cache to disk: `ptcache.bake_all` blocks Blender while it runs, so keep `scene.rigidbody_world.point_cache.frame_end` small and tell the user before a long one, or use `rigidbody.bake_to_keyframes`.
