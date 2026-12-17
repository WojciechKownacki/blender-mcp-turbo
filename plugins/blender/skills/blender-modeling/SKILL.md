---
name: blender-modeling
description: Build and edit 3D models in the user's open Blender with the blender tools - props, furniture, vehicles, buildings, creatures, terrain - from a wish, measurements or a reference picture. Covers workflow, scale, clean topology and checking the result.
---

# Modelling in Blender

## Work in few, big calls

1. **Plan** the object as parts with real sizes in metres. A chair seat is 0.45 m high, a door 2 m, a mug 0.1 m.
2. **Build everything in one `run` call**: all parts, materials, a light, a camera. Steps run in order and later ones can use earlier results. Fifty steps in one call are better than five calls.
3. **Read the answer before looking.** `objects` lists the world bounds of every part. Parts that should touch share a value; parts that should not, do not.
4. **Look** once with `view` and `angles: ["persp", "front", "right", "top"]`. Name what is wrong, part by part, then fix all of it in one more `run`.
5. **Check** with `scene` and `check: "mesh"` before you call it done. Put the steps under `fix` into a `run` call.

If the scene is not empty, call `scene` first and leave alone what the user made.

## Choose the right step

| Shape | Step |
|---|---|
| Boards, boxes, walls | `box`, then a BEVEL modifier |
| Round around an axis: bottles, wheels, lamps, columns | `lathe` with the half profile |
| Constant section along a path: pipes, frames, rails, handles | `sweep` |
| Changing section: boat hulls, blades, car bodies, sleeves | `loft` |
| Flat outline with thickness: signs, gears, brackets | `extrude`; with holes `curve` and `flat: true` |
| Organic: animals, handles that flow into a body | `blend`, then a SUBSURF or REMESH modifier if needed |
| Anything with a formula, ground | `surface`, `terrain` |
| Many copies | `location` with a list, `copy`, an ARRAY modifier, or `scatter` |

Details and worked examples: `references/shapes.md`. Changing existing meshes: `references/editing.md`. Sculpting, masks and levels of detail: `references/sculpting.md`. Working from a picture: `references/from-a-picture.md`.

## What makes a model look good

- **No perfectly sharp edges.** Give hard objects a BEVEL modifier (1-2 % of the size, 2-3 segments, `limit_method: "ANGLE"`) and `smooth: 30`.
- **Parts meet properly.** Let them overlap by a millimetre or two. Faces in the same plane flicker.
- **Details in three sizes.** Big form, then seams, trims and handles, then screws and feet. Most plain-looking models lack the middle size.
- **Thickness.** Sheets, cloth and leaves need a SOLIDIFY modifier or real thickness where their edge shows.
- **Keep modifiers** instead of applying them, so that the user can still change the model. Apply only before joining or exporting.
- **Names and collections** that a person understands. Attach parts with `parent` to one main object, so that the model moves as a whole.

## When something fails

The message names the step and usually the right spelling. Earlier steps stay done, so repeat only from the failing one. For anything these steps do not cover, ask `search`, which returns parameters and an example. `undo` takes back your last call.
