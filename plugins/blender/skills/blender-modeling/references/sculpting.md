# Sculpting and painting

Sculpting works through operators of the `op` step, with `mode: "SCULPT"`. Three things are needed, in this order: a brush, strokes, and for fine detail more faces.

## A brush stroke

Blender sculpts with the active brush, and a new scene has none: activate one first. The brushes that come with Blender are `Draw`, `Clay Strips`, `Smooth`, `Grab`, `Inflate`, `Crease` and others in `brushes/essentials_brushes-mesh_sculpt.blend/Brush/<name>`.

A stroke is a list of points. Each needs only a `location` on the surface in the world; the screen position is worked out from the 3D viewport. `size` is the brush radius in pixels and `pressure` goes from 0 to 1. The points should be on the side that the viewport looks at. The default view looks from the front, right and above (`view` with `angles: ["user"]` shows what it sees), so a sphere of radius 1 gets these:

```json
[
  {"op": "sphere", "name": "Clay", "radius": 1, "quads": 24, "smooth": true},
  {"op": "op", "id": "brush.asset_activate", "target": "Clay", "mode": "SCULPT",
   "args": {"asset_library_type": "ESSENTIALS", "relative_asset_identifier": "brushes/essentials_brushes-mesh_sculpt.blend/Brush/Draw"}},
  {"op": "op", "id": "sculpt.brush_stroke", "target": "Clay", "mode": "SCULPT",
   "args": {"mode": "NORMAL", "stroke": [
     {"location": [0.61, -0.68, 0.41], "size": 100},
     {"location": [0.72, -0.53, 0.44], "size": 100},
     {"location": [0.82, -0.36, 0.45], "size": 100},
     {"location": [0.88, -0.18, 0.44], "size": 100},
     {"location": [0.91, 0.0, 0.41], "size": 100}]}}
]
```

Look at the result with `view`, and use `mode: "INVERT"` to cut in instead of build up. A stroke only changes vertices that exist, so the mesh needs about one vertex per two millimetres of the finest detail; see below.

## Masks

A mask protects vertices from the brush: black (0) moves, white (1) stays. Fill the whole mesh, then paint or cut it away; a filter turns it into a smooth edge.

```json
[
  {"op": "sphere", "name": "Head", "radius": 1, "quads": 24, "smooth": true},
  {"op": "op", "id": "paint.mask_flood_fill", "target": "Head", "mode": "SCULPT", "args": {"mode": "VALUE", "value": 1}},
  {"op": "op", "id": "paint.mask_flood_fill", "target": "Head", "mode": "SCULPT", "args": {"mode": "INVERT"}},
  {"op": "op", "id": "sculpt.mask_filter", "target": "Head", "mode": "SCULPT", "args": {"filter_type": "SMOOTH"}}
]
```

## Levels of detail

A MULTIRES modifier keeps the base mesh and stores each finer level on top, so that sculpting at level 3 can be undone down to level 0 for animation. Subdivide once per level; the new faces come from the smooth surface.

```json
[
  {"op": "sphere", "name": "Stone", "radius": 1, "quads": 8, "smooth": true},
  {"op": "modifier", "target": "Stone", "type": "MULTIRES"},
  {"op": "op", "id": "object.multires_subdivide", "target": "Stone", "mode": "OBJECT", "args": {"modifier": "Multires", "mode": "CATMULL_CLARK"}},
  {"op": "op", "id": "object.multires_subdivide", "target": "Stone", "mode": "OBJECT", "args": {"modifier": "Multires", "mode": "CATMULL_CLARK"}},
  {"op": "op", "id": "object.multires_subdivide", "target": "Stone", "mode": "OBJECT", "args": {"modifier": "Multires", "mode": "CATMULL_CLARK"}}
]
```

Then `levels`, `sculpt_levels` and `render_levels` of the modifier choose what is shown, sculpted and rendered. Without detail to keep, `object.voxel_remesh` gives an even mesh of any density in one go; `sculpt.mesh_filter` smooths or inflates the whole of it.

## Painting a texture

The same strokes paint an image on the model. It needs UVs, an image slot in the material, a brush and a colour:

```json
[
  {"op": "sphere", "name": "Ball", "radius": 1, "quads": 16, "smooth": true},
  {"op": "op", "id": "uv.smart_project", "target": "Ball", "mode": "EDIT", "elements": "all"},
  {"op": "op", "id": "paint.add_texture_paint_slot", "target": "Ball", "mode": "TEXTURE_PAINT",
   "args": {"type": "BASE_COLOR", "slot_type": "IMAGE", "name": "Paint", "width": 256, "height": 256, "color": [1, 1, 1, 1]}},
  {"op": "op", "id": "brush.asset_activate", "target": "Ball", "mode": "TEXTURE_PAINT",
   "args": {"asset_library_type": "ESSENTIALS", "relative_asset_identifier": "brushes/essentials_brushes-mesh_texture.blend/Brush/Paint Hard"}},
  {"op": "set", "path": "context.tool_settings.image_paint.unified_paint_settings.color", "value": [0.9, 0.1, 0.1]},
  {"op": "op", "id": "paint.image_paint", "target": "Ball", "mode": "TEXTURE_PAINT",
   "args": {"mode": "NORMAL", "stroke": [
     {"location": [0.61, -0.68, 0.41], "size": 40},
     {"location": [0.72, -0.53, 0.44], "size": 40},
     {"location": [0.82, -0.36, 0.45], "size": 40}]}}
]
```

To bake the detail of a heavy model into a normal map or colours of a light one, use the `bake` step of the game-assets skill; it needs no brush.
