# Characters and clothing

## Body

- Start with `blend` and `mirror: true` for the masses, at true height (1.7-1.8 m, 7.5 heads; stylised 4-6). Arms out at 45 degrees, palms down, legs slightly apart.
- The melted skin has an even grid, good for sculpting and baking. The game mesh needs fewer faces that follow the body: REMESH with `mode: "VOXEL"` or `object.quadriflow_remesh` with `target_faces`, then loops by hand where it bends.
- **Loops at joints**: three edge loops around elbow, knee, finger and wrist; more on the outside than in the bend. Shoulder and hip need loops that run around the limb and over the body, not a straight cut.
- Quads where it bends, triangles are fine elsewhere. Poles with five or more edges belong on flat areas.

## Clothing

- Start from the body, so that it fits: copy the faces, push them out along the normals by the thickness of the cloth, then loosen what hangs.
- **Remove the body below** closed clothing, with a margin of a few centimetres under the rim. It saves triangles and nothing can poke through.
- Give sleeves, collar and hem a visible thickness. Inside, two or three centimetres are enough; nobody looks deeper.
- The outline tells outfits apart: collar, shoulders, belt, skirts, gloves and boots. Colour alone does not.
- Armour plates stay rigid: full weight to one bone each, with a gap or cloth between plates.

```json
[
  {"op": "cylinder", "name": "Torso", "radius": 0.16, "radius_top": 0.19, "height": 0.5, "segments": 20, "cuts": 8, "caps": false, "location": [0, 0, 1.2], "scale": [1, 0.7, 1]},
  {"op": "edit", "target": "Torso", "apply": "scale"},
  {"op": "copy", "target": "Torso", "name": "Vest", "location": [0, 0, 1.2], "linked": false},
  {"op": "bmesh", "target": "Vest", "do": [
    {"op": "transform", "on": {"verts": "all"}, "scale": [1.08, 1.08, 1]},
    {"op": "transform", "on": {"verts": {"max": [null, null, -0.2]}}, "scale": [1.12, 1.12, 1]}
  ]},
  {"op": "modifier", "target": "Vest", "type": "SOLIDIFY", "thickness": 0.006, "offset": 1},
  {"op": "armature", "name": "Skeleton", "bones": [
    {"name": "spine", "head": [0, 0, 0.95], "tail": [0, 0, 1.2]},
    {"name": "chest", "head": [0, 0, 1.2], "tail": [0, 0, 1.45], "parent": "spine"}
  ]},
  {"op": "op", "id": "object.parent_set", "target": ["Torso", "Skeleton"], "active": "Skeleton", "args": {"type": "ARMATURE_AUTO"}},
  {"op": "modifier", "target": "Vest", "type": "DATA_TRANSFER", "name": "Weights", "object": "Torso", "use_vert_data": true, "data_types_verts": ["VGROUP_WEIGHTS"], "vert_mapping": "POLYINTERP_NEAREST"},
  {"op": "op", "id": "object.datalayout_transfer", "target": "Vest", "args": {"modifier": "Weights"}},
  {"op": "modifier", "target": "Vest", "type": "ARMATURE", "object": "Skeleton"}
]
```

## Weights

- Clothing takes its weights from the body with DATA_TRANSFER, as above. Then body and cloth bend together.
- At most four bones per vertex, on phones better two or three: `object.vertex_group_limit_total` with `limit`, then `object.vertex_group_normalize_all`.
- Test with a few hard poses: arms up, deep squat, twisted waist. Look at armpit, crotch, elbow and knee from close up. Cloth that pokes through is moved outward at rest, not covered with more triangles.

## Levels of detail

Level 1 with half, level 2 with a quarter of the triangles. Remove first what does not change the outline: fingers become a mitten, inner faces and buckles go. Keep the loops at shoulder, hip, elbow and knee on every level, and the same bones and materials.
