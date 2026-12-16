# Procedural materials

The `nodes` step builds a whole graph. `tree` is `material:NAME`; a missing material is created with its Principled BSDF and output. Links read `"node.Output -> node.Input"`; `BsdfPrincipled` is the shader that is there already. `ramp` sets the stops of a ValToRGB node.

Object coordinates keep the texture the same size on every part, without UVs.

## Wood with grain

```json
[
  {"op": "box", "name": "Board", "size": [1, 0.2, 0.03]},
  {"op": "nodes", "tree": "material:Wood", "nodes": {
    "Coords": {"type": "TexCoord"},
    "Stretch": {"type": "Mapping", "inputs": {"Scale": [1.5, 14, 14]}},
    "Grain": {"type": "TexNoise", "inputs": {"Scale": 3, "Detail": 8, "Distortion": 1.2}},
    "Tones": {"type": "ValToRGB", "ramp": [[0.3, "#5e3a1e"], [0.55, "#9a6a3c"], [0.75, "#b98a55"]]},
    "Relief": {"type": "Bump", "inputs": {"Strength": 0.15, "Distance": 0.01}}
  }, "links": ["Coords.Object -> Stretch.Vector", "Stretch.Vector -> Grain.Vector", "Grain.Fac -> Tones.Fac", "Tones.Color -> BsdfPrincipled.Base Color", "Grain.Fac -> Relief.Height", "Relief.Normal -> BsdfPrincipled.Normal"]},
  {"op": "material", "name": "Wood", "roughness": 0.55, "target": "Board"}
]
```

The grain runs along the axis with the smallest scale.

## Worn metal: rust in patches

```json
[
  {"op": "sphere", "name": "Cannonball", "radius": 0.1, "quads": 24, "smooth": true},
  {"op": "nodes", "tree": "material:Rusty iron", "nodes": {
    "Patches": {"type": "TexNoise", "inputs": {"Scale": 18, "Detail": 10, "Roughness": 0.65}},
    "Where": {"type": "ValToRGB", "ramp": [[0.48, "#000000"], [0.58, "#ffffff"]]},
    "Color": {"type": "Mix", "data_type": "RGBA", "inputs": {"A_Color": "#6f7276", "B_Color": "#7a3b1c"}},
    "Metal": {"type": "ValToRGB", "ramp": [[0.0, "#ffffff"], [1.0, "#000000"]]},
    "Relief": {"type": "Bump", "inputs": {"Strength": 0.35, "Distance": 0.005}}
  }, "links": ["Patches.Fac -> Where.Fac", "Where.Color -> Color.Factor_Float", "Color.Result_Color -> BsdfPrincipled.Base Color", "Where.Color -> Metal.Fac", "Metal.Color -> BsdfPrincipled.Metallic", "Where.Color -> BsdfPrincipled.Roughness", "Patches.Fac -> Relief.Height", "Relief.Normal -> BsdfPrincipled.Normal"]},
  {"op": "edit", "target": "Cannonball", "material": "Rusty iron"}
]
```

## Image textures

Colours and normal maps get the right colour space and the normal map node by themselves:
`{"op": "material", "name": "Bricks", "color": {"image": "/path/color.png"}, "roughness": {"image": "/path/rough.png"}, "normal": {"image": "/path/normal.png"}}`. The mesh needs UVs; the shape steps make them, except `blend`.

## Finding out more

`search` with `kind: "node"` gives the sockets and choices of any node. Sockets that depend on a setting, like those of `Mix`, exist several times; their identifier such as `A_Color` picks one.
