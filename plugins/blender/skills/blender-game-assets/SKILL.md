---
name: blender-game-assets
description: Make models in the user's open Blender ready for games with the blender tools - triangle budgets for phones and PC, levels of detail, UV maps, baking detail into textures, characters and clothing, pivots, and export to Unity, Unreal, Godot or glTF.
---

# Assets for games

## Budgets

Ask for the target. Without an answer start from these common sizes, counted in triangles of the final mesh:

| Asset | Phone | PC |
|---|---|---|
| Small prop | 100-500 | 500-3 000 |
| Furniture, weapon | 500-2 000 | 3 000-15 000 |
| Main character with clothing | 8 000-15 000 | 30 000-80 000 |
| Bones per vertex | 2-4 | 4 |
| Texture | 512-1024 | 2048 |
| Materials per object | 1 | 1-3 |

Triangles go where the outline is and where joints bend. Flat areas need none.

## Order of work

1. Model with modifiers, real size, front looking to -Y.
2. Levels of detail: copy with `linked: false` and add DECIMATE with `ratio` 0.5 and 0.2. Check the outline of each with `view`. Characters need hand-made levels that keep the loops at the joints.
3. UVs, then bake or texture.
4. Pivot and transform: origin at the floor or the grip with `edit` and `origin`, then `apply: "transform"`. Scale must be 1.
5. `scene` with `check: "final"`, which looks at the mesh after its modifiers: no doubles, no flipped, empty or overlapping faces, no holes in solid things, and a count within the budget.
6. `file` with `export`.

```json
[
  {"op": "lathe", "name": "Barrel", "segments": 16, "smooth": 50,
   "profile": [[0, 0], [0.26, 0], [0.31, 0.25], [0.32, 0.45], [0.31, 0.65], [0.26, 0.9], [0, 0.9]],
   "material": {"name": "Barrel", "color": "#8a5a33", "roughness": 0.7}},
  {"op": "op", "id": "uv.smart_project", "target": "Barrel", "mode": "EDIT", "elements": "all", "args": {"angle_limit": 1.15, "island_margin": 0.01}},
  {"op": "copy", "target": "Barrel", "name": "Barrel_LOD1", "location": [1, 0, 0], "linked": false},
  {"op": "modifier", "target": "Barrel_LOD1", "type": "DECIMATE", "ratio": 0.5},
  {"op": "edit", "target": ["Barrel", "Barrel_LOD1"], "origin": "bottom"},
  {"op": "edit", "target": "Barrel", "apply": "transform"}
]
```

## UVs and baking

- Hard objects: mark seams on sharp edges with `mark`, then `uv.unwrap`; or `uv.smart_project` for quick results. Organic ones: seams where nobody looks.
- Detail of a heavy model goes into the normal map of a light one at the same place. One `bake` step does what Blender asks for: it makes the UV map, the image and its node when they are missing, bakes with Cycles at a few samples and puts the engine back, packs the image, and plugs it into the material of the light model (a normal map through the node it needs). `type` is NORMAL, DIFFUSE, ROUGHNESS, AO, EMIT and others of Blender; `size` is the side of the image; `cage_extrusion` is how far the rays start above the light surface (about 3 % of the size). The answer gives the image name and its `variation`, which is near 0 if nothing was written, for example because the models are too far apart.

```json
[
  {"op": "sphere", "name": "Heavy", "radius": 0.5, "quads": 64, "smooth": true,
   "modifiers": [{"type": "DISPLACE", "strength": 0.02, "texture_coords": "LOCAL"}]},
  {"op": "sphere", "name": "Light", "radius": 0.5, "segments": 24, "rings": 12, "smooth": true, "material": {"name": "Baked", "roughness": 0.6}},
  {"op": "bake", "high": "Heavy", "low": "Light", "type": "NORMAL", "size": 512, "image": "Relief", "samples": 4, "cage_extrusion": 0.03}
]
```

- `bake` packs the image, so that `file` with `save` keeps it. Painting by hand works as sculpting does (see the modelling skill): a texture slot with `paint.add_texture_paint_slot`, a brush from `brush.asset_activate`, then `paint.image_paint` with strokes of locations.

## Export

| Target | File | Options for `file` |
|---|---|---|
| Godot, web, most engines | `.glb` | none; modifiers are applied |
| Unity | `.fbx` | `{"apply_scale_options": "FBX_SCALE_ALL", "axis_forward": "-Z", "axis_up": "Y", "add_leaf_bones": false}` |
| Unreal | `.fbx` | `{"axis_forward": "-Z", "axis_up": "Y", "add_leaf_bones": false, "mesh_smooth_type": "FACE"}` |

Give `target` to export only the asset. Import the file into a new collection and look at it once; that finds lost materials and wrong axes.

Characters, clothing and armour: `references/characters.md`.
