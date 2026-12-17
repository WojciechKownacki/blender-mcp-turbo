# Changelog

## 1.0.1

Fixes found by three independent testers of 1.0.0.

- The pictures from straight above (`top`) and below (`bottom`), and from any angle with an elevation of 90 degrees, were turned by half a turn. All views now match the numpad views of Blender.
- Every request now has an undo step of its own. Before, requests that came less than a fifth of a second apart shared one, and the first `undo` took back the work before the request as well. Python code that only looks at the scene no longer leaves an empty step.
- Blender could crash when a second assistant changed the scene, or an undo step was written, while a render that its client had given up was still running. Changes and pictures now wait until that render has ended, and are refused with a reason after 20 seconds.
- A client that sent something that was not a frame sometimes lost the error message, because Windows reset the connection. The add-on now lets the client read it.
- The mesh check reports triangles that are far larger than the rest of the mesh (`oversized_triangles`).
- `inspect` takes an `offset`, and a long list says how many items are left and where the next page starts.
- A brush stroke can be given by `location` alone; the mouse position is worked out. Sculpting with a brush, masks and levels (multires) and painting a texture are shown in the modelling skill.
- New step `bake`: bakes a normal map (or colour, roughness, emission) from a heavy model onto a light one in one step, with the UV map, image and node made when they are missing.
- The game-assets skill describes a character with clothing for a game, with limits for phones and PC.
- The list of undo steps kept by the add-on is cut to the length that Blender keeps.
- Tests: the keyframe test no longer depends on when Blender handles its own frame notice, and the broken-frame test tries 40 times.

## 1.0.0

First release.
