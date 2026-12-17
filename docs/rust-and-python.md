# What runs in Rust and what runs in Python

Blender lets only its own main thread touch scene data (`bpy`). So the work splits along one line:

- **The Python add-on** (`addon/blender_mcp/`) does everything that must read or change Blender's data, and nothing else. It runs inside Blender, on Blender's timer, in slices (see `jobs.py`).
- **The Rust server** (`src/`) does everything that needs no `bpy`: the protocol with the client, arithmetic on arrays, pictures, searching, and checking the input before Blender sees it. It can run, answer and refuse while Blender is busy, closed or hung.

Where both could do a piece of work, it is done once, in Rust, and the add-on only moves the result into or out of Blender as one binary block (a frame: 16 bytes of prefix, a JSON header, then raw arrays). The add-on never parses a mesh as text.

## Table

"Gain" compares with the old bridge 0.2.0 (server and add-on in Python-style per-call JSON), or with the same work done in numpy, the fastest way to do it in the add-on. All values are medians. Series A: 5 alternating rounds on a quiet machine, a fresh Blender per round, Windows 11, Blender 5.3.1, i7-13700F. Series B: one short run on the same machine (it was loaded by a game, so absolute times are about 30 to 50% worse than in series A; a ratio is still fair because both sides ran in the same minute).

| Operation | Runs in | Why there | Measured gain | Source |
|---|---|---|---|---|
| JSON-RPC, tool list, cancel, progress | Rust | no `bpy`; must answer while Blender is busy | read after a pause 2.94 ms to 0.35 ms (8x); create after a pause 4.54 ms to 0.91 ms (5x); start 11.9 ms to 12.0 ms (no gain) | series A, rows "read after a pause", "create after a pause", "server start" |
| Primitive shapes, lathe, sweep, loft, extrude, surface, blend | Rust (arrays), Python (`foreach_set`) | geometry is arithmetic on arrays; Blender only needs the finished arrays | 100k vertices 406.6 ms to 69.7 ms (5.8x); 1M vertices 4467 ms to 764 ms (5.8x); window stall 237.7 ms to 12.3 ms, and 2656 ms to 106 ms | series A, rows "100k vertices", "1M vertices", "stall in ..." |
| Terrain from a formula | Rust (formula compiler `expr.rs`, noise, grid) | a formula over a million points is pure arithmetic; the client sends one short formula instead of a million points | 1M vertices: Rust 112 ms against 1724 ms for the same noise in numpy (15x); 100k vertices: Rust 19.8 ms. Whole call in Blender 222 ms (series A) | series B `BL-2.10-rust-vs-python`, "terrain" |
| Mesh check (open edges, flipped and empty faces, slivers, duplicates, islands, oversized triangles) | Rust, from arrays the add-on sends | no `bpy` needed once the arrays are out; runs on threads | 1M vertices: Rust 454 ms for the full report (including moving 16 MB through a frame) against 1346 ms for numpy doing only three of its checks (open edges, empty faces, duplicate vertices): at least 3x, and more work done | series B, "mesh check" |
| Picture comparison (outline overlap, widths in bands, the picture of both) | Rust, from two pixel buffers | pixel arithmetic and JPEG; Blender only draws the model's silhouette | 800x600 against 1920x1080: Rust 38.5 ms including the JPEG against 100.5 ms for numpy without the JPEG (2.6x) | series B, "picture comparison" |
| Picture of the viewport (`view`, `render` result) | Blender (GPU offscreen draw, `render`), Rust (tiling, JPEG, base64) | drawing needs Blender's GPU context; encoding needs nothing | one picture 173.3 ms to 20.0 ms (8.7x); 2147 kB to 20.6 kB (104x smaller) | series A, rows "image", "image bytes" |
| Search in the catalogue of operators, types and properties | Rust ranks; the add-on lists once per session | the list comes from `bpy`; ranking and matching do not | not measured separately; it ranks a list that is held in memory, and no `bpy` call is involved | |
| Creating and changing objects, materials, node graphs, modifiers, curves, text, armatures, keys, weights, bmesh edits, bake | Python | every one is a call into `bpy` | none claimed; this is where Blender's own time is spent. One empty step in a scene of 500 objects costs 12 to 16 ms, all of it Blender's evaluation of the scene | series B, `BL-2.4` measurements |
| Operators by name, properties by path, `python`, files, undo, render job, second Blender for animations | Python | only reachable from inside Blender | none claimed | |
| `session`, `setup` (find Blender, install the add-on, register the plugin) | Rust | they have to work when Blender does not run | not applicable | |

## Where a move to Rust did not pay

- **500 small steps** take longer than in the old bridge (series A: 61.2 ms to 99.3 ms), because the add-on now works in 3 ms slices and lets Blender redraw between them. The price buys a window that stays usable: the longest stall during those 500 steps went from 77.4 ms to 39.8 ms (series A), and in later measurements to about 15 to 22 ms.
- **Server start** is the same as in the old bridge (about 12 ms); both are small native programs.
- **Building the mesh inside Blender is the floor.** For 1M vertices Blender needs about 386 ms to create and evaluate the mesh from numpy arrays, with no bridge at all (series B, the floor measured inside Blender). The whole call takes 764 ms, so about half of it is Blender's own work that no server can shorten.

## The rule for new work

1. Needs `bpy` or the main thread: Python, in `addon/blender_mcp/`.
2. Pure computation on data that can be sent as arrays: Rust, in `src/`, with a unit test that needs no Blender.
3. A rule that both sides would need (a limit, a name): write it in Rust and let the add-on obey the answer, so there is one place for it.
