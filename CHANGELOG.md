# Changelog

## 1.0.3

- `bake` now also bakes hair with dynamics and fluid domains. Hair goes the way of cloth. A fluid domain is played in the second Blender, because its own bake job does not run there, and the scene then replays it from the folder (play the timeline from its first frame). Rigid bodies still bake in the window.
- `bake` gives every cache a name of its own and reads its number back from Blender, so a cloth that stands behind another modifier (Subdivision, Armature) or has a name with letters outside ASCII comes back. Before, the files were looked for by the place of the modifier and "wrote no frames" was the answer.
- A mesh step with a million vertices costs the server 390 ms instead of 545 ms: the step is read in one pass, and the check for equal faces uses a cheap hash. Against the old bridge, a mesh of 1M vertices is built 8.4 times faster (4161 ms against 493 ms), and one of 100k vertices 6.4 times faster; what is left is mostly Blender itself.
- The tool list is 17.8 kB (it was 17.6 kB).

## 1.0.2

- New tool `bake`: cloth, soft bodies and particle emitters are baked in a second Blender without a window, and the scene reads the result back as external caches. The window of Blender stays usable meanwhile (in a test with 22,801 cloth vertices and 150 frames the window stopped for 20.4 s when baked in place and for 0.16 s with `bake`). Rigid bodies still bake in the window, because Blender 5.3 crashes when their cache is moved to disk.
- A picture that takes minutes now sends a progress notice about every second (the seconds it has run, without a total), so that a client does not take a long render for silence.
- The window stops for less time during a long request: work goes in slices of 3 ms, and the scene is evaluated in a slice of its own at the end.
- A request with a whole mesh in it is read in one pass instead of two; the server needs about a sixth less time for one million vertices.
- `docs/rust-and-python.md` says what runs in Rust and what in Python, with the measured gain of each move.
- The tool list is 17.6 kB (it was 16.4 kB) because of `bake`.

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
