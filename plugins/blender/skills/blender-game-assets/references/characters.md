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

## A character with clothing for a game, in order

Limits first; they decide how much detail the body can have. Without a target take the left column for phones and tablets, the right one for PC and consoles.

| | Phone | PC |
|---|---|---|
| Triangles, body and clothing together | 8 000-15 000 | 30 000-80 000 |
| Level 1 and 2 | 50 % and 25 % of level 0 | 50 % and 25 % |
| Bones in the skeleton | at most 60 | at most 150 |
| Bones per vertex | 2-3, never more than 4 | 4 |
| Materials on the whole character | 1-2 | 3-5 |
| Textures | one atlas of 1024, 512 for the face | 2048 per set |
| Skinned meshes | 1-2, join body and clothes where the clothes never come off | one per piece that can be changed |

1. **Body.** `blend` with `mirror: true` for the masses, then a mesh with quads that follow the body: 3 loops at each elbow, knee and wrist, rings round the limb at shoulder and hip. Poles with five edges lie on flat parts, never in a joint. Apply the scale (`edit` with `apply: "scale"`), so that it is 1.
2. **Clothing.** Copy the faces of the body, push them out by the thickness of the cloth, give sleeves, collar and hem their own thickness, remove the body below closed clothing (see above).
3. **Skeleton.** One bone chain per limb and spine, bones inside the limbs with a slight bend at knee and elbow, sides named `.L` and `.R`. Fingers as one bone each on phones.
4. **Weights.** `object.parent_set` with `ARMATURE_AUTO` for the body; the clothing takes the weights from the body with `DATA_TRANSFER`. Then `object.vertex_group_limit_total` with `limit` 3 (4 on PC) and `object.vertex_group_normalize_all`, so that every vertex has weights that add up to 1.
5. **Levels of detail.** Copy with `linked: false` and add DECIMATE `ratio` 0.5 and 0.25, then check the outline with `view` from the front and the side. The same bones and materials on every level.
6. **Check.** `scene` with `check: "final"` for each level: no doubles, flipped or empty faces, and the face count within the table. Then count what only the skin shows, in `python`:

```python
body = bpy.data.objects["Hero"]
worst = max(len([g for g in v.groups if g.weight > 0.001]) for v in body.data.vertices)
loose = sum(1 for v in body.data.vertices if not [g for g in v.groups if g.weight > 0.001])
result = {"bones_per_vertex": worst, "without_weights": loose, "bones": len(bpy.data.armatures["Skeleton"].bones),
          "materials": len(body.material_slots), "triangles": sum(len(p.vertices) - 2 for p in body.data.polygons)}
```

   The first number is at most 3 or 4, the second 0, and the others stay within the table.

A small complete example, a body with an outfit, three bones, weights limited to three per vertex and two levels of detail:

```json
[
  {"op": "cylinder", "name": "Hero", "radius": 0.18, "height": 1.7, "segments": 16, "cuts": 20, "location": [0, 0, 0.85], "smooth": true, "material": {"name": "Skin", "color": "#c98f6b", "roughness": 0.6}},
  {"op": "edit", "target": "Hero", "apply": "scale"},
  {"op": "copy", "target": "Hero", "name": "Coat", "offset": [0, 0, 0], "linked": false},
  {"op": "bmesh", "target": "Coat", "do": [{"op": "transform", "on": {"verts": "all"}, "scale": [1.1, 1.1, 1]}]},
  {"op": "modifier", "target": "Coat", "type": "SOLIDIFY", "thickness": 0.01, "offset": 1},
  {"op": "material", "name": "Cloth", "color": "#27408b", "roughness": 0.8, "target": "Coat"},
  {"op": "armature", "name": "Skeleton", "bones": [
    {"name": "hips", "head": [0, 0, 0.8], "tail": [0, 0, 1.0]},
    {"name": "spine", "head": [0, 0, 1.0], "tail": [0, 0, 1.4], "parent": "hips"},
    {"name": "head", "head": [0, 0, 1.4], "tail": [0, 0, 1.7], "parent": "spine"}
  ]},
  {"op": "op", "id": "object.parent_set", "target": ["Hero", "Skeleton"], "active": "Skeleton", "args": {"type": "ARMATURE_AUTO"}},
  {"op": "op", "id": "object.vertex_group_limit_total", "target": "Hero", "args": {"group_select_mode": "ALL", "limit": 3}},
  {"op": "op", "id": "object.vertex_group_normalize_all", "target": "Hero", "args": {"group_select_mode": "ALL", "lock_active": false}},
  {"op": "modifier", "target": "Coat", "type": "DATA_TRANSFER", "name": "Weights", "object": "Hero", "use_vert_data": true, "data_types_verts": ["VGROUP_WEIGHTS"], "vert_mapping": "POLYINTERP_NEAREST"},
  {"op": "op", "id": "object.datalayout_transfer", "target": "Coat", "args": {"modifier": "Weights"}},
  {"op": "modifier", "target": "Coat", "type": "ARMATURE", "object": "Skeleton"},
  {"op": "copy", "target": "Hero", "name": "Hero_LOD1", "location": [1, 0, 0.85], "linked": false},
  {"op": "modifier", "target": "Hero_LOD1", "type": "DECIMATE", "ratio": 0.5},
  {"op": "copy", "target": "Hero", "name": "Hero_LOD2", "location": [2, 0, 0.85], "linked": false},
  {"op": "modifier", "target": "Hero_LOD2", "type": "DECIMATE", "ratio": 0.25}
]
```

## Weights

- Clothing takes its weights from the body with DATA_TRANSFER, as above. Then body and cloth bend together.
- At most four bones per vertex, on phones better two or three: `object.vertex_group_limit_total` with `limit`, then `object.vertex_group_normalize_all`.
- Test with a few hard poses: arms up, deep squat, twisted waist. Look at armpit, crotch, elbow and knee from close up. Cloth that pokes through is moved outward at rest, not covered with more triangles.

## Levels of detail

Level 1 with half, level 2 with a quarter of the triangles. Remove first what does not change the outline: fingers become a mitten, inner faces and buckles go. Keep the loops at shoulder, hip, elbow and knee on every level, and the same bones and materials.
