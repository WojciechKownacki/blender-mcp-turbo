# Shapes with examples

Every block is a list for `steps` in one `run` call.

## Table: boxes, bevels and copies of one mesh

`location` with a list makes linked copies: change one leg and all change.

```json
[
  {"op": "box", "name": "Table top", "size": [1.6, 0.8, 0.04], "location": [0, 0, 0.73], "smooth": 30,
   "material": {"name": "Oak", "color": "#b07a45", "roughness": 0.5},
   "modifiers": [{"type": "BEVEL", "width": 0.008, "segments": 3, "limit_method": "ANGLE"}]},
  {"op": "cylinder", "name": "Leg", "radius": 0.018, "radius_top": 0.03, "height": 0.71, "segments": 24, "smooth": 30,
   "location": [[0.7, 0.3, 0.355], [-0.7, 0.3, 0.355], [0.7, -0.3, 0.355], [-0.7, -0.3, 0.355]], "material": "Oak"},
  {"op": "edit", "target": "Leg*", "parent": "Table top"}
]
```

## Bottle: half a profile, turned

Points are `[radius, height]` from bottom to top. `profile_steps` rounds the line; repeat a point to keep a corner sharp. For thickness go up the outside and down the inside.

```json
[
  {"op": "lathe", "name": "Bottle", "segments": 64, "profile_steps": 6, "smooth": 60,
   "profile": [[0, 0], [0.035, 0], [0.037, 0.004], [0.037, 0.13], [0.034, 0.16], [0.014, 0.2], [0.0135, 0.245], [0.0155, 0.247], [0.0155, 0.255], [0.011, 0.255], [0.0105, 0.2], [0.031, 0.158], [0.034, 0.13], [0.034, 0.008], [0, 0.006]],
   "material": {"name": "Green glass", "color": "#2f6b3a", "transmission": 1, "roughness": 0.05, "ior": 1.5}}
]
```

## Handle and frame: a section along a path

A `radius` makes a tube, a `section` any profile. `taper` spreads sizes over the length. `closed` joins the ends. Corners keep their thickness.

```json
[
  {"op": "sweep", "name": "Handle", "radius": 0.006, "sides": 16, "path_steps": 8, "smooth": true, "taper": [1, 0.8, 1],
   "path": [[-0.06, 0, 0], [-0.06, -0.03, 0.005], [0.06, -0.03, 0.005], [0.06, 0, 0]]},
  {"op": "sweep", "name": "Picture frame", "closed": true, "location": [0, 0, 0.5],
   "section": [[0, 0], [0.04, 0], [0.04, 0.01], [0.025, 0.02], [0, 0.015]],
   "path": [[-0.3, 0, -0.2], [0.3, 0, -0.2], [0.3, 0, 0.2], [-0.3, 0, 0.2]]}
]
```

## Blade: from section to section

All sections run in the same direction. Different point counts are evened out. `steps` rounds between them.

```json
[
  {"op": "loft", "name": "Blade", "smooth": 25, "steps": 4,
   "sections": [
     [[-0.025, 0, 0], [0, -0.004, 0], [0.025, 0, 0], [0, 0.004, 0]],
     [[-0.022, 0, 0.5], [0, -0.0035, 0.5], [0.022, 0, 0.5], [0, 0.0035, 0.5]],
     [[-0.014, 0, 0.72], [0, -0.002, 0.72], [0.014, 0, 0.72], [0, 0.002, 0.72]],
     [[-0.0005, 0, 0.8], [0, -0.0005, 0.8], [0.0005, 0, 0.8], [0, 0.0005, 0.8]]
   ],
   "material": {"name": "Steel", "color": "#c8ccd0", "metallic": 1, "roughness": 0.25}}
]
```

## Plate with holes

```json
[
  {"op": "curve", "name": "Bracket", "kind": "POLY", "flat": true, "extrude": 0.002,
   "splines": [
     [[-0.05, -0.02], [0.05, -0.02], [0.05, 0.02], [-0.05, 0.02]],
     [[0.03, 0.005], [0.035, 0.003], [0.035, -0.003], [0.03, -0.005], [0.025, -0.003], [0.025, 0.003]]
   ]},
  {"op": "edit", "target": "Bracket", "apply": "modifiers"}
]
```

Holes in solid bodies: a BOOLEAN modifier whose `object` is a hidden cutter. Keep it above the BEVEL modifier.

```json
[
  {"op": "box", "name": "Block", "size": [0.2, 0.1, 0.05], "smooth": 30},
  {"op": "cylinder", "name": "Drill", "radius": 0.015, "height": 0.1, "segments": 48, "location": [0.05, 0, 0]},
  {"op": "modifier", "target": "Block", "type": "BOOLEAN", "object": "Drill", "operation": "DIFFERENCE", "solver": "EXACT"},
  {"op": "modifier", "target": "Block", "type": "BEVEL", "width": 0.002, "segments": 2, "limit_method": "ANGLE"},
  {"op": "edit", "target": "Drill", "hide": true}
]
```

## Creature: melted bodies

Parts are added in order. `smoothness` is the width of the soft joint in metres. `mirror` copies the side with x > 0. Raise `detail` for small features.

```json
[
  {"op": "blend", "name": "Piglet", "mirror": true, "smoothness": 0.06, "detail": 72, "parts": [
    {"shape": "sphere", "radius": [0.16, 0.26, 0.15], "at": [0, 0, 0.28]},
    {"shape": "sphere", "radius": [0.11, 0.12, 0.11], "at": [0, -0.27, 0.36]},
    {"shape": "cylinder", "radius": 0.045, "height": 0.08, "round": 0.012, "at": [0, -0.39, 0.34], "rotation": [90, 0, 0], "smoothness": 0.02},
    {"shape": "capsule", "at": [0.08, -0.15, 0.2], "to": [0.09, -0.15, 0.04], "radius": 0.045, "radius_end": 0.035},
    {"shape": "capsule", "at": [0.08, 0.15, 0.2], "to": [0.09, 0.15, 0.04], "radius": 0.05, "radius_end": 0.035},
    {"shape": "sphere", "radius": [0.04, 0.015, 0.055], "at": [0.08, -0.25, 0.47], "rotation": [20, 25, 0], "smoothness": 0.02}
  ], "material": {"name": "Pink skin", "color": "#e8a59b", "roughness": 0.6, "subsurface": 0.1}}
]
```

## Ground with things on it

Formulas know `+ - * / % **`, comparisons, `sin cos tan abs sqrt min max clamp smoothstep mix floor` and the noises `noise(x,y)`, `fbm(x,y,octaves)`, `ridged(x,y,octaves)`. `scatter` adds light instances; `slope` leaves steep parts bare.

```json
[
  {"op": "terrain", "name": "Hills", "size": [60, 60], "cuts": 250, "height": "6*ridged(x/30,y/30,6)*smoothstep(4,20,sqrt(x*x+y*y)) + 0.4*fbm(x/4,y/4,4)",
   "material": {"name": "Grass", "color": "#5d7a3a", "roughness": 0.9}},
  {"op": "blend", "name": "Rock", "detail": 24, "smoothness": 0.1, "location": [0, 0, -20],
   "parts": [{"shape": "box", "size": [0.6, 0.5, 0.35], "round": 0.1}, {"shape": "box", "size": [0.35, 0.4, 0.4], "round": 0.08, "at": [0.15, 0.1, 0.08], "rotation": [20, 10, 35]}],
   "material": {"name": "Stone", "color": "#8a8780", "roughness": 0.95}},
  {"op": "scatter", "on": "Hills", "instance": "Rock", "count": 300, "scale": [0.3, 1.6], "slope": 35, "name": "Rocks"}
]
```
