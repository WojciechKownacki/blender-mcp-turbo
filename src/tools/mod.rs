//! What the server offers. Descriptions are written for the model: they have to be enough
//! to make the first call right, because every extra round costs seconds.

use serde_json::{Value, json};

pub struct Tool {
    pub name: &'static str,
    title: &'static str,
    description: &'static str,
    effect: Effect,
    input: fn() -> Value,
    output: Option<fn() -> Value>,
}

/// Decides whether the client asks the user before a call.
enum Effect {
    /// Only looks. May run at the same time as other calls.
    Reads,
    /// Changes the open scene in a way that undo takes back, or writes new files.
    Adds,
    /// May destroy work or touch things outside the scene: the client asks first.
    Asks,
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn choice(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

fn list(items: Value) -> Value {
    json!({ "type": "array", "items": items })
}

fn anything() -> Value {
    json!({ "type": "object", "additionalProperties": true })
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "run",
        title: "Build in Blender",
        description: include_str!("run.md"),
        effect: Effect::Adds,
        input: || {
            let step = json!({
                "type": "object",
                "properties": { "op": { "type": "string" }, "as": { "type": "string" } },
                "required": ["op"],
                "additionalProperties": true,
            });
            let label = text("Name of the undo step, for the user.");
            object(json!({ "steps": list(step), "label": label }), &["steps"])
        },
        output: Some(|| {
            let bounds = json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "min": list(json!({ "type": "number" })),
                    "max": list(json!({ "type": "number" })),
                },
                "additionalProperties": true,
            });
            json!({
                "type": "object",
                "properties": { "results": list(anything()), "objects": list(bounds) },
                "required": ["results", "objects"],
            })
        }),
    },
    Tool {
        name: "view",
        title: "Look at the scene",
        description: "See the Blender scene: returns one JPEG with a labelled tile per angle \
(content[0]; in code mode show it with image(result.content[0])). It frames the target, or \
everything visible, by itself and does not move the user's view. Look after every bigger change. \
Angles: persp, persp_left, persp_back, persp_low, front, back, left, right, top, bottom, camera, \
user, or [azimuth, elevation] in degrees. Shading: solid (fast, for shape), material, rendered \
(scene lights, EEVEE). wire shows the topology, normals paints wrong-facing sides red, isolate \
hides everything but the target.",
        effect: Effect::Reads,
        input: || {
            let angle =
                json!({ "anyOf": [{ "type": "string" }, list(json!({ "type": "number" }))] });
            object(
                json!({
                    "angles": list(angle),
                    "target": { "anyOf": [{ "type": "string" }, list(json!({ "type": "string" }))] },
                    "size": {
                        "type": "array", "items": { "type": "integer" },
                        "description": "Pixels of one tile. Default [640,480], or [448,336] for several angles.",
                    },
                    "shading": choice(&["solid", "material", "rendered"]),
                    "wire": { "type": "boolean" },
                    "normals": { "type": "boolean" },
                    "isolate": { "type": "boolean" },
                    "frame": { "type": "integer" },
                }),
                &[],
            )
        },
        output: None,
    },
    Tool {
        name: "compare",
        title: "Compare with a picture",
        description: "Compare the outline of the model with a reference picture on disk, at the same \
height: returns a picture (content[0]) with the reference, the model's outline drawn over it in red, \
and both laid over each other (white shared, red only the model, blue only the reference), and \
numbers: overlap (1 is perfect), width to height of both, and their width in bands from top to \
bottom. Works best with a plain background and a straight view. Use it when the user gives a picture \
to model from, and correct the bands that differ most.",
        effect: Effect::Reads,
        input: || {
            let angle =
                json!({ "anyOf": [{ "type": "string" }, list(json!({ "type": "number" }))] });
            object(
                json!({
                    "reference": text("Path of the picture"),
                    "angle": angle,
                    "target": { "anyOf": [{ "type": "string" }, list(json!({ "type": "string" }))] },
                    "frame": { "type": "integer" },
                }),
                &["reference"],
            )
        },
        output: None,
    },
    Tool {
        name: "scene",
        title: "List the scene",
        description: "List what is in the open Blender scene: settings, selection, and a page of \
objects with type, parent, world bounds (min, max), face count, modifiers and materials. Filter by \
name pattern, type (MESH, LIGHT, ...) or collection. check examines each mesh for holes, flipped, \
overlapping or empty faces, doubles, slivers, triangles far larger than the rest, loose parts and \
broken symmetry, says where they are \
and gives a ready repair step; 'mesh' looks at the mesh itself, 'final' at the result of its \
modifiers. Call it first when the scene is not empty, and with check before an export.",
        effect: Effect::Reads,
        input: || {
            object(
                json!({
                    "name": text("Pattern such as Leg*"),
                    "type": { "type": "string" },
                    "collection": { "type": "string" },
                    "check": choice(&["mesh", "final"]),
                    "offset": { "type": "integer" },
                    "limit": { "type": "integer", "description": "Default 50" },
                }),
                &[],
            )
        },
        output: Some(|| {
            json!({
                "type": "object",
                "properties": {
                    "objects": list(anything()),
                    "matching": { "type": "integer" },
                    "next_offset": { "type": "integer" },
                },
                "required": ["objects", "matching"],
                "additionalProperties": true,
            })
        }),
    },
    Tool {
        name: "inspect",
        title: "Read Blender data",
        description: "Read any Blender data by path, several at once: \
data.objects[\"Cube\"].modifiers[0], data.materials[\"Wood\"].node_tree.nodes, \
scene.render.resolution_x. A struct comes back with all its properties, a collection with its \
names, as many as limit; a longer one says how many more there are and the offset of the next page. \
depth 2 also writes out what it contains. Paths start with data, scene, view_layer, \
context, preferences or window_manager. The same paths work in the set, call and keys steps of run.",
        effect: Effect::Reads,
        input: || {
            object(
                json!({
                    "paths": list(json!({ "type": "string" })),
                    "depth": { "type": "integer" },
                    "limit": { "type": "integer", "description": "Most items per collection, default 100" },
                    "offset": { "type": "integer", "description": "Items to skip in a long collection; the answer names the next offset" },
                }),
                &["paths"],
            )
        },
        output: Some(
            || json!({ "type": "object", "properties": { "values": anything() }, "required": ["values"] }),
        ),
    },
    Tool {
        name: "search",
        title: "Search Blender's functions",
        description: "Find out how to do something in this Blender: searches all operators, data \
types, nodes, modifiers, constraints and mesh operations, add-ons included, by name or meaning. \
Returns the best matches, and for the first one (or for an exact name such as mesh.subdivide, \
SUBSURF or ShaderNodeTexNoise) all parameters with defaults and choices and an example step for run.",
        effect: Effect::Reads,
        input: || {
            object(
                json!({
                    "query": { "type": "string" },
                    "kind": choice(&["operator", "type", "node", "modifier", "constraint", "mesh"]),
                    "limit": { "type": "integer", "description": "Default 8" },
                }),
                &["query"],
            )
        },
        output: Some(|| {
            json!({
                "type": "object",
                "properties": { "matches": list(anything()), "details": anything() },
                "required": ["matches"],
            })
        }),
    },
    Tool {
        name: "render",
        title: "Render to a file",
        description: "Render the scene camera to a new file and return the path and a small \
picture of it (content[0]). Blender stays usable meanwhile. engine, samples, resolution, camera, \
frame and transparent count for this render only. frames [first, last] renders an animation, to \
.mp4 or to numbered pictures, in a second Blender without a window. Without a path the file goes next to the .blend file. Use view for \
quick looks; use this for the result.",
        effect: Effect::Adds,
        input: || {
            let whole = || json!({ "type": "integer" });
            object(
                json!({
                    "path": text(".png .jpg .webp .exr .tif .mp4; must not exist yet"),
                    "engine": choice(&["EEVEE", "CYCLES", "WORKBENCH"]),
                    "samples": whole(),
                    "resolution": list(whole()),
                    "camera": { "type": "string" },
                    "frame": whole(),
                    "frames": list(whole()),
                    "transparent": { "type": "boolean" },
                }),
                &[],
            )
        },
        output: None,
    },
    Tool {
        name: "bake",
        title: "Bake cloth, soft bodies, particles, hair and fluids",
        description: "Bake every cloth, soft body, particle emitter, hair with dynamics and fluid \
domain of the scene in a second Blender without a window, and put the result back as external \
caches: the timeline shows the baked motion at once and Blender stays usable meanwhile. A fluid \
domain is set to replay from its folder: play the timeline from its first frame. frames [first, \
last] sets the range of all of them; without it each keeps its own. The answer lists what was \
baked and the folder of the caches (next to the .blend file, or in the temporary folder of an \
unsaved scene). Rigid bodies are not baked here: Blender cannot move their cache to disk; use \
ptcache.bake_all or rigidbody.bake_to_keyframes. Hair made of curves or Geometry Nodes has no \
cache to bake.",
        effect: Effect::Adds,
        input: || object(json!({ "frames": list(json!({ "type": "integer" })) }), &[]),
        output: None,
    },
    Tool {
        name: "file",
        title: "Import, export and save",
        description: "Work with files without overwriting any. import and export by extension: \
.glb .gltf .fbx .obj .stl .ply .usd .abc .svg .bvh; export takes a target to write only some \
objects, options go to Blender's importer or exporter. save writes a new .blend file (copy:true \
keeps working in the current one). append brings names of a kind (objects, collections, materials, \
node_groups) from another .blend; without names it lists them.",
        effect: Effect::Adds,
        input: || {
            object(
                json!({
                    "action": choice(&["import", "export", "save", "append"]),
                    "path": { "type": "string" },
                    "target": { "anyOf": [{ "type": "string" }, list(json!({ "type": "string" }))] },
                    "options": anything(),
                    "copy": { "type": "boolean" },
                    "kind": { "type": "string" },
                    "names": list(json!({ "type": "string" })),
                    "link": { "type": "boolean" },
                }),
                &["action", "path"],
            )
        },
        output: Some(anything),
    },
    Tool {
        name: "replace_file",
        title: "Overwrite or close a file",
        description: "File actions that can lose work, so the user is asked: save over the open \
.blend (no path) or over another file, export over an existing file, open another .blend, or start \
a new scene. open and new drop unsaved changes.",
        effect: Effect::Asks,
        input: || {
            object(
                json!({
                    "action": choice(&["save", "export", "open", "new"]),
                    "path": { "type": "string" },
                    "target": { "anyOf": [{ "type": "string" }, list(json!({ "type": "string" }))] },
                    "options": anything(),
                    "empty": { "type": "boolean", "description": "new: without the default cube, default true" },
                }),
                &["action"],
            )
        },
        output: Some(anything),
    },
    Tool {
        name: "python",
        title: "Run Python in Blender",
        description: "Run Python inside Blender, for what the steps of run cannot do. The user is \
asked each time, so prefer run. bpy, bmesh, mathutils, math and np are ready. The value of the last \
expression comes back, with everything printed. Blender's window stands still while code runs; it \
is stopped after timeout seconds (default 60).",
        effect: Effect::Asks,
        input: || {
            object(
                json!({ "code": { "type": "string" }, "timeout": { "type": "number" } }),
                &["code"],
            )
        },
        output: Some(|| {
            json!({
                "type": "object",
                "properties": { "result": {}, "output": { "type": "string" } },
                "required": ["output"],
            })
        }),
    },
    Tool {
        name: "undo",
        title: "Undo in Blender",
        description: "Take back your last changes in Blender, or redo them. One run call is one \
step; calls that follow each other without a pause share a step. It stops before a change that the \
user or another assistant made; others:true goes on, so ask the user first.",
        effect: Effect::Adds,
        input: || {
            object(
                json!({
                    "steps": { "type": "integer" },
                    "redo": { "type": "boolean" },
                    "others": { "type": "boolean" },
                }),
                &[],
            )
        },
        output: Some(anything),
    },
    Tool {
        name: "session",
        title: "Choose a Blender",
        description: "Show which running Blenders can be reached and which one is in use, or select \
one by pid. Only needed when a call reports that Blender cannot be reached or when several are open.",
        effect: Effect::Reads,
        input: || {
            object(
                json!({ "select": { "type": "integer", "description": "pid" } }),
                &[],
            )
        },
        output: Some(anything),
    },
    Tool {
        name: "setup",
        title: "Install the add-on or start Blender",
        description: "install puts the Blender add-on that this server needs into the user's \
Blender and enables it; start opens Blender and waits until it can be reached. The user is asked \
first. blender is the path of the program, needed only if it is not found by itself.",
        effect: Effect::Asks,
        input: || {
            object(
                json!({
                    "action": choice(&["install", "start"]),
                    "blender": { "type": "string" },
                }),
                &["action"],
            )
        },
        output: Some(anything),
    },
];

/// The `tools` array of a tools/list answer, always in the same order.
pub fn listing(with_output_schemas: bool) -> String {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|tool| {
            let mut entry = json!({
                "name": tool.name,
                "title": tool.title,
                "description": tool.description.trim(),
                "inputSchema": (tool.input)(),
                "annotations": {
                    "readOnlyHint": matches!(tool.effect, Effect::Reads),
                    "destructiveHint": matches!(tool.effect, Effect::Asks),
                    "openWorldHint": matches!(tool.effect, Effect::Asks),
                },
            });
            if let Some(output) = tool.output.filter(|_| with_output_schemas) {
                entry["outputSchema"] = output();
            }
            entry
        })
        .collect();
    Value::from(tools).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex drops descriptions and then details from input schemas above this size.
    const CODEX_SCHEMA_LIMIT: usize = 5000;
    /// Claude Code cuts the description of a tool that its tool search found after this.
    const CLAUDE_TEXT_LIMIT: usize = 16_384;

    #[test]
    fn descriptions_and_schemas_reach_the_model_whole() {
        for tool in TOOLS {
            assert!(
                (tool.input)().to_string().len() < CODEX_SCHEMA_LIMIT,
                "{}",
                tool.name
            );
            let length = tool.description.chars().count();
            assert!(length < CLAUDE_TEXT_LIMIT, "{}", tool.name);
        }
    }

    #[test]
    fn the_listing_is_valid_and_stable() {
        let tools: Vec<Value> = serde_json::from_str(&listing(true)).unwrap();
        assert_eq!(tools.len(), TOOLS.len());
        assert_eq!(listing(true), listing(true));
        assert!(!listing(false).contains("outputSchema"));
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
            let asks =
                ["python", "replace_file", "setup"].contains(&tool["name"].as_str().unwrap());
            assert_eq!(tool["annotations"]["destructiveHint"], asks);
        }
    }
}
