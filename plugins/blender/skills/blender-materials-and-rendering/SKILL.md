---
name: blender-materials-and-rendering
description: Give models in the user's open Blender believable materials, light and a good camera, and render pictures or films with the blender tools. Covers material recipes, procedural textures, node graphs, light setups, EEVEE and Cycles.
---

# Materials, light and render

## Materials

`material` sets the Principled BSDF. Colours as `#rrggbb` are what a colour picker shows. The same name changes an existing material.

| Surface | Keys |
|---|---|
| Painted wood, plastic | `roughness` 0.35-0.6 |
| Car paint, lacquer | `roughness` 0.4, `coat` 1, `coat_roughness` 0.05 |
| Bare metal | `metallic` 1, `roughness` 0.15-0.4, colour steel `#c8ccd0`, brass `#d4a94e`, copper `#c9785a`, gold `#e2b64a` |
| Glass, water | `transmission` 1, `roughness` 0-0.05, `ior` 1.5 or 1.33 |
| Rubber, stone, soil | `roughness` 0.85-1 |
| Skin, wax, marble | `subsurface` 0.1-0.3 |
| Cloth | `roughness` 0.9, `sheen` 0.5 |
| Light source | `emission` colour, `emission_strength` 5-30 |

Nothing real is pure black or white: stay between `#141414` and `#f0f0f0`. One roughness over a whole surface looks like plastic. Procedural wood, rust and image textures with ready node graphs: `references/procedural.md`.

## Light

Always light the scene; the default is dark. This suits most objects of about one metre. Scale positions with the object and power with the square of the distance.

```json
[
  {"op": "box", "name": "Subject", "size": 0.8, "location": [0, 0, 0.4], "smooth": 30, "modifiers": [{"type": "BEVEL", "width": 0.03, "segments": 4}],
   "material": {"name": "Clay", "color": "#c98f6b", "roughness": 0.6}},
  {"op": "plane", "name": "Floor", "size": [30, 30], "material": {"name": "Backdrop", "color": "#b9b4ac", "roughness": 0.8}},
  {"op": "light", "name": "Key", "type": "AREA", "power": 250, "size": 1.5, "location": [2.2, -2.2, 2.8], "look_at": [0, 0, 0.4], "color": "#fff1e0"},
  {"op": "light", "name": "Fill", "type": "AREA", "power": 60, "size": 3, "location": [-3, -1.5, 1.8], "look_at": [0, 0, 0.4], "color": "#dfe9ff"},
  {"op": "light", "name": "Rim", "type": "AREA", "power": 200, "size": 1, "location": [-1, 2.8, 2.4], "look_at": [0, 0, 0.5]},
  {"op": "world", "color": "#c8d4e6", "strength": 0.25},
  {"op": "camera", "name": "Shot", "lens": 70, "location": [2.6, -3.6, 1.7], "look_at": [0, 0, 0.35]}
]
```

A light behind the subject can draw a hard edge on the backdrop; `"data": {"spread": 0.9}` narrows it.

Outdoors use one `SUN` (`power` 3-5, `size` 1-3 degrees) and `world` with `"sky": true` at `strength` 0.3-1.

## Camera

- Portrait and product: `lens` 70-100 from further away. Rooms: 24-35. Below 24 everything bends.
- Aim slightly below the middle of the object and from a little above.
- Check the frame with `view`, `angles: ["camera"]`, `shading: "rendered"`, before you render.

## Render

`render` writes a new file and returns a small picture of it. The scene keeps its own settings.

- EEVEE is quick: `samples` 64. For glass, soft shadows between many surfaces and product pictures use `engine: "CYCLES"`, `samples` 128-256.
- `transparent: true` with .png cuts out the object. `frames: [1, 120]` with .mp4 makes a film.
- `frames` renders a copy of the scene in a second Blender without a window. One such call is quicker than a `render` for every frame, and cancelling it ends it at once.
- Washed-out colours come from the view transform. For bright, clean colours:

```json
[
  {"op": "set", "path": "scene.view_settings.view_transform", "value": "Standard"},
  {"op": "set", "path": "scene.render", "props": {"resolution_x": 1600, "resolution_y": 1000}}
]
```

Look at the picture and judge it: is the subject bright enough, do edges catch light, does anything float, is the background calm?
