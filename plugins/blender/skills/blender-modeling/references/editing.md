# Changing existing meshes

Nobody can guess the numbers of edges and faces. The `bmesh` step chooses them by what they are.

| Choice | Meaning |
|---|---|
| `{"faces": "all"}` | everything |
| `{"faces": {"normal": [0,0,1], "angle": 20}}` | faces that look this way, give or take 20 degrees (default 30) |
| `{"edges": {"sharp": 30}}` | edges where faces meet at more than 30 degrees |
| `{"edges": {"along": [0,0,1]}}` | edges that run this way |
| `{"verts": {"min": [null,null,0.4]}}` | above z = 0.4; `null` leaves an axis open |
| `{"faces": {"nearest": [0,-1,0.5]}}` | the single closest one |
| `{"edges": {"boundary": true}}` | the rim of an opening |
| `{"faces": "new"}` | what the operation before has made |

Filters combine. Coordinates and directions are those of the object, not of the world.

```json
[
  {"op": "box", "name": "Drawer", "size": [0.5, 0.4, 0.2]},
  {"op": "bmesh", "target": "Drawer", "do": [
    {"op": "inset", "on": {"faces": {"normal": [0, 0, 1]}}, "thickness": 0.015},
    {"op": "extrude", "on": {"faces": {"nearest": [0, 0, 0.1]}}, "by": -0.185},
    {"op": "bevel", "on": {"edges": {"sharp": 60, "along": [0, 0, 1]}}, "offset": 0.004, "segments": 2, "affect": "EDGES"}
  ]},
  {"op": "edit", "target": "Drawer", "smooth": 30}
]
```

`matched` in the answer tells how many elements each operation took. If that number surprises you, the choice was wrong.

- `extrude` and `inset` work along the normals; `by` also takes a vector. `transform` moves, scales and turns around the middle of the choice.
- `mark` sets what others read: `crease` for SUBSURF, `bevel_weight` for BEVEL with `limit_method: "WEIGHT"`, `seam` for unwrapping, `sharp` for shading, `material` for the slot number.
- Every operator of `bmesh.ops` works too: `subdivide_edges`, `bridge_loops`, `remove_doubles`, `recalc_face_normals`, `holes_fill`, `dissolve_limit`, `triangulate`. `search` with `kind: "mesh"` lists their parameters.
- Operators of edit mode run with `op`, `mode: "EDIT"` and `elements`, which takes the same choices:

```json
[
  {"op": "box", "name": "Crate", "size": 0.5, "smooth": true},
  {"op": "op", "id": "mesh.faces_shade_flat", "target": "Crate", "mode": "EDIT", "elements": {"faces": {"normal": [0, 0, 1]}}}
]
```

## Repair

`scene` with `check: "mesh"` finds holes, doubles, flipped, empty and overlapping faces and says where. Run the steps it gives under `fix` with the name of the object as `target`. Open edges are right for cloth, leaves and planes.
