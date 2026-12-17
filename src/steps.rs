//! Prepares the steps of a `run` call for Blender.
//!
//! Steps that describe geometry are turned into finished mesh data here, so a short
//! description can become a million vertices without any of them passing through JSON.
//! All other steps travel to the add-on exactly as they came.

use crate::blend::{self, Body, Part};
use crate::expr::Formula;
use crate::mesh::{self, Mesh, Vec3};
use serde::Deserialize;
use serde::de::{Deserializer, Error as _, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::str::FromStr;

/// Steps that build a mesh from a description. Their names are also the `op` values.
const SHAPES: &[&str] = &[
    "box", "cylinder", "sphere", "torus", "plane", "lathe", "sweep", "loft", "extrude", "surface",
    "terrain", "blend", "mesh",
];

/// Keys that any step creating an object accepts; the add-on handles them.
const COMMON: &[&str] = &[
    "as",
    "collection",
    "location",
    "material",
    "modifiers",
    "name",
    "parent",
    "props",
    "replace",
    "rotation",
    "scale",
    "smooth",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run<'a> {
    #[serde(borrow)]
    steps: Vec<&'a RawValue>,
    #[serde(borrow, default)]
    label: Option<Cow<'a, str>>,
}

/// The add-on takes no more than this in one request; see link.py.
const MAX_BODY: usize = 1 << 30;

/// Reads a call of plain mesh steps in one pass: the lists of a mesh step go straight into arrays
/// and the other keys keep their text. None means: `compile` then reads it and says what.
pub fn fast(arguments: &str) -> Option<(String, Vec<u8>)> {
    let (name, rest) = key(ws(arguments.strip_prefix('{')?))?;
    (name == "steps").then_some(())?;
    let mut text = ws(rest.strip_prefix('[')?);
    let (mut body, mut out) = (Vec::new(), String::with_capacity(arguments.len() + 64));
    out.push_str("{\"steps\":[");
    let mut first = true;
    loop {
        if let Some(after) = text.strip_prefix(']') {
            text = ws(after);
            break;
        }
        out.push_str(if std::mem::take(&mut first) { "" } else { "," });
        let (step, after) = read_step(text, &mut body)?;
        out.push_str(&step);
        text = ws(after);
        text = text.strip_prefix(',').map_or(text, ws);
    }
    ws(text.strip_prefix('}')?).is_empty().then_some(())?;
    out.push_str("]}");
    Some((out, body))
}

/// One step: a mesh step gives its vertices and faces here, every other key keeps its text.
fn read_step<'a>(text: &'a str, body: &mut Vec<u8>) -> Option<(String, &'a str)> {
    let whole = ws(text);
    let mut text = ws(whole.strip_prefix('{')?);
    let (mut keys, mut lists, mut op) = (BTreeMap::new(), Lists::default(), None);
    loop {
        let (name, value) = key(text)?;
        let value = ws(value);
        let after = match name {
            "op" => {
                let (token, rest) = skip(value)?;
                op = Some(serde_json::from_str::<Cow<str>>(token).ok()?);
                rest
            }
            "vertices" => points(value, &mut lists.vertices)?,
            "faces" => faces(value, &mut lists.faces)?,
            "uvs" => points(value, &mut lists.uvs)?,
            _ => {
                let (token, rest) = skip(value)?;
                let value: &'a RawValue = serde_json::from_str(token).ok()?;
                keys.insert(Cow::Borrowed(name), value);
                rest
            }
        };
        text = ws(after);
        if let Some(after) = text.strip_prefix(',') {
            text = ws(after);
            continue;
        }
        text = ws(text.strip_prefix('}')?);
        break;
    }
    let op = op?;
    if op != "mesh" {
        // A shape is built by `compile`; a step that is not a shape goes as it came.
        let step = whole[..whole.len() - text.len()].to_owned();
        return (!SHAPES.contains(&op.as_ref())).then_some((step, text));
    }
    let mut args = Args { keys, lists };
    let step = mesh_step("mesh", &mut args, body).ok()?;
    Some((step, text))
}

/// The text without the white space in front of it.
fn ws(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\n', '\r'])
}

/// A key of an object, and the text after its colon.
fn key(text: &str) -> Option<(&str, &str)> {
    let text = ws(text.strip_prefix('"')?);
    let end = text.find('"')?;
    let rest = ws(&text[end + 1..]);
    (!text[..end].contains('\\')).then_some((&text[..end], ws(rest.strip_prefix(':')?)))
}

/// The value that starts here and the text after it: brackets are counted, strings read whole.
fn skip(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    if !matches!(bytes.first()?, b'"' | b'{' | b'[') {
        let end = text.find([',', '}', ']', ' ', '\t', '\n', '\r'])?;
        return Some((&text[..end], &text[end..]));
    }
    let (mut at, mut depth, mut quoted) = (0, 0, false);
    loop {
        let byte = *bytes.get(at)?;
        at += 1;
        match (byte, quoted) {
            (b'\\', true) => at += 1,
            (b'"', _) => quoted = !quoted,
            (b'{' | b'[', false) => depth += 1,
            (b'}' | b']', false) => depth -= 1,
            _ => continue,
        }
        if !quoted && depth == 0 && matches!(byte, b'"' | b'}' | b']') {
            return Some((&text[..at], &text[at..]));
        }
    }
}

/// One number at the start of the text, and the text after it.
fn number<T: FromStr>(text: &str) -> Option<(T, &str)> {
    let bytes = text.as_bytes();
    let mut end = 0;
    while matches!(
        bytes.get(end),
        Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
    ) {
        end += 1;
    }
    Some((text[..end].parse().ok()?, &text[end..]))
}

/// The points of a list: `[[x, y, z], ...]` or one flat list of numbers.
fn points<'a, const N: usize, T: FromPoint<N>>(
    text: &'a str,
    into: &mut Option<Points<N, T>>,
) -> Option<&'a str> {
    let mut text = ws(text.strip_prefix('[')?);
    let mut points = Vec::new();
    // A flat list of numbers is read N at a time, a list of points one point at a time.
    let flat = !text.starts_with('[');
    let (mut partial, mut filled) = ([0.0; N], 0);
    while !text.starts_with(']') {
        if !flat && filled == 0 {
            text = ws(text.strip_prefix('[')?);
        }
        let (value, rest) = number::<f64>(text)?;
        partial[filled] = value;
        filled += 1;
        text = ws(rest);
        if filled == N {
            points.push(T::from_point(partial));
            filled = 0;
            if !flat {
                text = ws(text.strip_prefix(']')?);
            }
        }
        text = text.strip_prefix(',').map_or(text, ws);
    }
    (filled == 0).then_some(())?;
    *into = Some(Points(points));
    Some(ws(&text[1..]))
}

/// Faces as the flat list of their corners and where each one starts.
fn faces<'a>(text: &'a str, into: &mut Option<Faces>) -> Option<&'a str> {
    ws(text).starts_with("[[").then_some(())?; // no faces, or no lists of them: `compile` reads it
    let mut text = ws(text.strip_prefix('[')?);
    let mut faces = Faces::default();
    while !text.starts_with(']') {
        text = ws(text.strip_prefix('[')?);
        faces.starts.push(faces.corners.len() as i32);
        while !text.starts_with(']') {
            let (corner, rest) = number::<i32>(text)?;
            faces.corners.push(corner);
            text = ws(rest);
            text = text.strip_prefix(',').map_or(text, ws);
        }
        text = ws(&text[1..]);
        text = text.strip_prefix(',').map_or(text, ws);
    }
    *into = Some(faces);
    Some(ws(&text[1..]))
}

/// Parameters and body of the request to the add-on.
pub fn compile(arguments: &str) -> Result<(String, Vec<u8>), String> {
    let run: Run = serde_json::from_str(arguments).map_err(|error| error.to_string())?;
    let mut body = Vec::new();
    let mut out = String::with_capacity(arguments.len() + 64);
    out.push_str("{\"steps\":[");
    for (index, step) in run.steps.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let compiled = compile_step(step.get(), &mut body)
            .map_err(|problem| format!("step {index}: {problem}. Nothing was run"))?;
        out.push_str(&compiled);
        if body.len() > MAX_BODY {
            return Err(format!(
                "the meshes of steps 0 to {index} take more than 1 GB; split the call, use coarser \
                 meshes, or make copies of one mesh with a list of locations. Nothing was run"
            ));
        }
    }
    out.push(']');
    if let Some(label) = run.label {
        out.push_str(",\"label\":");
        out.push_str(&serde_json::Value::from(label).to_string());
    }
    out.push('}');
    Ok((out, body))
}

fn compile_step<'a>(step: &'a str, body: &mut Vec<u8>) -> Result<Cow<'a, str>, String> {
    // The keys keep their text; `fast` has already read the lists of a plain mesh step.
    let keys: BTreeMap<Cow<'a, str>, &'a RawValue> = serde_json::from_str(step)
        .map_err(|_| "a step must be an object like {\"op\":\"box\", ...}".to_owned())?;
    let op: Cow<str> = keys
        .get("op")
        .and_then(|value| serde_json::from_str(value.get()).ok())
        .ok_or("\"op\" is missing")?;
    let Some(shape) = SHAPES.iter().find(|shape| **shape == op) else {
        return Ok(Cow::Borrowed(step));
    };
    let mut args = Args {
        keys,
        lists: Lists::default(),
    };
    args.keys.remove("op");
    let out = mesh_step(shape, &mut args, body).map_err(|p| format!("{shape}: {p}"))?;
    Ok(Cow::Owned(out))
}

/// The finished step of a mesh: its data packed into the body, its other keys after it.
fn mesh_step(shape: &str, args: &mut Args, body: &mut Vec<u8>) -> Result<String, String> {
    let mesh = build(shape, args)?;
    let mut out = format!("{{\"op\":\"mesh\",\"shape\":\"{shape}\",\"data\":");
    out.push_str(&pack(&mesh, body));
    for (key, value) in &args.keys {
        out.push_str(&format!(",\"{key}\":{}", value.get()));
    }
    out.push('}');
    Ok(out)
}

/// Appends the arrays to the body and describes where they are.
fn pack(mesh: &Mesh, body: &mut Vec<u8>) -> String {
    let at = body.len();
    let floats = |body: &mut Vec<u8>, values: &[f32]| {
        body.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    };
    let integers = |body: &mut Vec<u8>, values: &[i32]| {
        body.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    };
    floats(body, mesh.vertices.as_flattened());
    integers(body, &mesh.corners);
    integers(body, &mesh.starts);
    floats(body, mesh.uvs.as_flattened());
    integers(body, mesh.edges.as_flattened());
    serde_json::json!({
        "at": at,
        "vertices": mesh.vertices.len(),
        "corners": mesh.corners.len(),
        "faces": mesh.starts.len(),
        "uvs": mesh.uvs.len(),
        "edges": mesh.edges.len(),
        "smooth": mesh.smooth,
    })
    .to_string()
}

/// The lists of a mesh step that `fast` read on its way.
#[derive(Default)]
struct Lists {
    vertices: Option<Points<3, [f32; 3]>>,
    faces: Option<Faces>,
    edges: Option<Vec<[i32; 2]>>,
    uvs: Option<Points<2, [f32; 2]>>,
}

struct Args<'a> {
    keys: BTreeMap<Cow<'a, str>, &'a RawValue>,
    lists: Lists,
}

impl<'a> Args<'a> {
    fn optional<T: Deserialize<'a>>(&mut self, key: &str) -> Result<Option<T>, String> {
        let Some(value) = self.keys.remove(key) else {
            return Ok(None);
        };
        serde_json::from_str(value.get())
            .map(Some)
            .map_err(|error| {
                // The position counts from the start of this value, which would only mislead.
                let text = error.to_string();
                format!("{key}: {}", text.split(" at line ").next().unwrap_or(&text))
            })
    }

    fn get<T: Deserialize<'a>>(&mut self, key: &str, default: T) -> Result<T, String> {
        Ok(self.optional(key)?.unwrap_or(default))
    }

    fn required<T: Deserialize<'a>>(&mut self, key: &str) -> Result<T, String> {
        self.optional(key)?
            .ok_or_else(|| format!("{key} is missing"))
    }

    /// Rejects misspelled keys. `own` lists the keys that the shape has already taken.
    fn finish(&self, own: &str) -> Result<(), String> {
        let unknown = self.keys.keys().find(|key| !COMMON.contains(&key.as_ref()));
        match unknown {
            None => Ok(()),
            Some(key) => Err(format!(
                "unknown key {key:?}; it takes {own} and the common keys {}",
                COMMON.join(", ")
            )),
        }
    }
}

/// One number for all axes, or one per axis.
#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
enum Each<const N: usize, T> {
    Same(T),
    #[serde(bound(deserialize = "[T; N]: Deserialize<'de>"))]
    Own([T; N]),
}

impl<const N: usize, T: Copy> Each<N, T> {
    fn all(self) -> [T; N] {
        match self {
            Each::Same(value) => [value; N],
            Each::Own(values) => values,
        }
    }
}

fn positive(key: &str, value: f64) -> Result<f64, String> {
    if value > 0.0 && value.is_finite() {
        Ok(value)
    } else {
        Err(format!("{key} must be greater than 0"))
    }
}

fn build(shape: &str, args: &mut Args) -> Result<Mesh, String> {
    match shape {
        "box" => {
            let size = args.get("size", Each::Same(1.0))?.all();
            let cuts = args.get("cuts", Each::Same(1))?.all();
            args.finish("size, cuts")?;
            for side in size {
                positive("size", side)?;
            }
            mesh::cuboid(size, cuts)
        }
        "cylinder" => {
            let radius = positive("radius", args.get("radius", 0.5)?)?;
            let top = args.get("radius_top", radius)?.max(0.0);
            let height = positive("height", args.get("height", 1.0)?)?;
            let segments = args.get("segments", 32)?;
            let cuts = args.get("cuts", 1usize)?.max(1);
            let caps = args.get("caps", true)?;
            args.finish("radius, radius_top, height, segments, cuts, caps")?;
            let profile: Vec<[f64; 2]> = (0..=cuts)
                .map(|step| step as f64 / cuts as f64)
                .map(|share| [radius + (top - radius) * share, height * (share - 0.5)])
                .collect();
            mesh::lathe(&profile, segments, 360.0, false, caps)
        }
        "sphere" => {
            let radius = positive("radius", args.get("radius", 0.5)?)?;
            let segments = args.get("segments", 32)?;
            let rings = args.get("rings", 16usize)?.max(2);
            let quads = args.optional::<usize>("quads")?;
            args.finish("radius, segments, rings, quads")?;
            if let Some(cuts) = quads {
                return mesh::cube_sphere(radius, cuts);
            }
            let profile: Vec<[f64; 2]> = (0..=rings)
                .map(|ring| std::f64::consts::PI * ring as f64 / rings as f64)
                .map(|angle| [radius * angle.sin(), -radius * angle.cos()])
                .collect();
            let mut mesh = mesh::lathe(&profile, segments, 360.0, false, false)?;
            mesh.smooth = Some(180.0);
            Ok(mesh)
        }
        "torus" => {
            let radius = positive("radius", args.get("radius", 0.5)?)?;
            let tube = positive("tube", args.get("tube", 0.15)?)?;
            let segments = args.get("segments", 48)?;
            let sides = args.get("sides", 16)?;
            args.finish("radius, tube, segments, sides")?;
            let profile: Vec<[f64; 2]> = mesh::circle(tube, sides)
                .iter()
                .map(|[x, y]| [x + radius, *y])
                .collect();
            let mut mesh = mesh::lathe(&profile, segments, 360.0, true, false)?;
            mesh.smooth = Some(180.0);
            Ok(mesh)
        }
        "plane" => {
            let [x, y] = args.get("size", Each::Same(1.0))?.all();
            let cuts = args.get("cuts", Each::Same(1))?.all();
            args.finish("size, cuts")?;
            positive("size", x)?;
            positive("size", y)?;
            let mut mesh = mesh::surface(&mesh::Surface {
                formulas: [None; 3],
                u: [-x / 2.0, x / 2.0],
                v: [-y / 2.0, y / 2.0],
                segments: cuts,
                wrap: [false; 2],
            })?;
            mesh.smooth = None;
            Ok(mesh)
        }
        "lathe" => {
            let profile: Vec<[f64; 2]> = args.required("profile")?;
            let smooth = args.get("profile_steps", 1)?;
            let segments = args.get("segments", 48)?;
            let angle = args.get("angle", 360.0)?;
            let closed = args.get("closed", false)?;
            let caps = args.get("caps", false)?;
            args.finish("profile, profile_steps, segments, angle, closed, caps")?;
            if let Some(bad) = profile.iter().position(|[radius, _]| *radius < 0.0) {
                return Err(format!(
                    "profile point {bad} has a negative distance from the axis"
                ));
            }
            let line: Vec<Vec3> = profile.iter().map(|[r, z]| [*r, *z, 0.0]).collect();
            let profile: Vec<[f64; 2]> = mesh::smooth_line(&line, smooth, closed)
                .iter()
                .map(|[radius, height, _]| [radius.max(0.0), *height])
                .collect();
            mesh::lathe(&profile, segments, angle, closed, caps)
        }
        "sweep" => sweep(args),
        "loft" => {
            let sections: Vec<Points<3>> = args.required("sections")?;
            let closed = args.get("closed", true)?;
            let ring = args.get("ring", false)?;
            let caps = args.get("caps", true)?;
            let steps = args.get("steps", 1)?;
            args.finish("sections, steps, closed, ring, caps")?;
            let sections: Vec<Vec<Vec3>> = sections.into_iter().map(|section| section.0).collect();
            mesh::loft(&sections, closed, ring, caps, steps)
        }
        "extrude" => {
            let outline: Points<2> = args.required("outline")?;
            let height = args.get("height", 1.0)?;
            let taper = args.get("taper", 1.0)?;
            args.finish("outline, height, taper")?;
            if height == 0.0 {
                return Err("height must not be 0".into());
            }
            mesh::extrude(&outline.0, height, taper)
        }
        "surface" => surface(args),
        "blend" => {
            let parts: Vec<BlendPart> = args.required("parts")?;
            let smooth = args.get("smoothness", 0.1)?;
            let mirror = args.get("mirror", false)?;
            let detail = args.get("detail", 64usize)?;
            args.finish("parts, smoothness, mirror, detail")?;
            if !(8..=512).contains(&detail) {
                return Err(
                    "detail is the number of cells along the longest side, 8 to 512".into(),
                );
            }
            let parts: Result<Vec<Part>, String> = parts
                .into_iter()
                .enumerate()
                .map(|(index, part)| {
                    part.build(smooth)
                        .map_err(|problem| format!("part {index}: {problem}"))
                })
                .collect();
            blend::blend(&parts?, mirror, detail)
        }
        "terrain" => {
            let [x, y] = args.get("size", Each::Same(10.0))?.all();
            let cuts = args.get("cuts", Each::Same(128))?.all();
            let height: Cow<str> = args.required("height")?;
            let constants = args.get("constants", HashMap::new())?;
            args.finish("size, cuts, height, constants")?;
            positive("size", x)?;
            positive("size", y)?;
            let height = Formula::parse(&height, &["x", "y"], &constants)
                .map_err(|problem| format!("height: {problem}"))?;
            mesh::surface(&mesh::Surface {
                formulas: [None, None, Some(&height)],
                u: [-x / 2.0, x / 2.0],
                v: [-y / 2.0, y / 2.0],
                segments: cuts,
                wrap: [false; 2],
            })
        }
        "mesh" => {
            let Points(vertices) = match args.lists.vertices.take() {
                Some(vertices) => vertices,
                None => args.required("vertices")?,
            };
            let Faces { corners, starts } = match args.lists.faces.take() {
                Some(faces) => faces,
                None => args.get("faces", Faces::default())?,
            };
            let edges = match args.lists.edges.take() {
                Some(edges) => edges,
                None => args.get("edges", Vec::new())?,
            };
            let Points(uvs) = match args.lists.uvs.take() {
                Some(uvs) => uvs,
                None => args.get("uvs", Points(Vec::new()))?,
            };
            args.finish("vertices, faces, edges, uvs")?;
            let uvs = match uvs.len() {
                0 => uvs,
                count if count == corners.len() => uvs,
                count if count == vertices.len() => corners
                    .iter()
                    .map(|&corner| uvs.get(corner as usize).copied().unwrap_or_default())
                    .collect(),
                count => {
                    return Err(format!(
                        "uvs has {count} entries; give one per vertex ({}) or one per face corner ({})",
                        vertices.len(),
                        corners.len()
                    ));
                }
            };
            let mesh = Mesh {
                vertices,
                corners,
                starts,
                uvs,
                edges,
                smooth: None,
            };
            mesh.check()?;
            Ok(mesh)
        }
        _ => Err("unknown shape".into()),
    }
}

/// One body of a `blend` step.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlendPart<'a> {
    #[serde(borrow)]
    shape: Cow<'a, str>,
    #[serde(default)]
    at: Vec3,
    #[serde(default)]
    rotation: Vec3,
    radius: Option<Each<3, f64>>,
    size: Option<Each<3, f64>>,
    height: Option<f64>,
    tube: Option<f64>,
    to: Option<Vec3>,
    radius_end: Option<f64>,
    #[serde(default)]
    round: f64,
    smoothness: Option<f64>,
    #[serde(default)]
    cut: bool,
}

impl BlendPart<'_> {
    fn build(self, smooth: f64) -> Result<Part, String> {
        let radii = self.radius.map_or([0.5; 3], Each::all);
        for radius in radii {
            positive("radius", radius)?;
        }
        let radius = radii[0];
        let half = positive("height", self.height.unwrap_or(1.0))? / 2.0;
        let body = match &*self.shape {
            "sphere" => Body::Ellipsoid { radii },
            "box" => {
                let size = self.size.map_or([1.0; 3], Each::all);
                for side in size {
                    positive("size", side)?;
                }
                let half = size.map(|side| side / 2.0);
                let round = self
                    .round
                    .clamp(0.0, half.into_iter().fold(f64::MAX, f64::min));
                Body::Box { half, round }
            }
            "cylinder" => Body::Cylinder {
                radius,
                half,
                round: self.round.clamp(0.0, radius.min(half)),
            },
            "torus" => Body::Torus {
                radius,
                tube: positive("tube", self.tube.unwrap_or(0.15))?,
            },
            "capsule" => {
                let to = mesh::sub(
                    self.to.ok_or("a capsule goes from \"at\" to \"to\"")?,
                    self.at,
                );
                positive("the length of a capsule", mesh::length(to))?;
                let end = positive("radius_end", self.radius_end.unwrap_or(radius))?;
                Body::Capsule { to, radius, end }
            }
            other => {
                return Err(format!(
                    "no shape {other:?}; use sphere, box, cylinder, torus or capsule"
                ));
            }
        };
        let [x, y, z] = self.rotation.map(f64::to_radians);
        let turn = |p: Vec3| {
            // Around x, then y, then z, like everywhere in Blender.
            let p = [
                p[0],
                p[1] * x.cos() - p[2] * x.sin(),
                p[1] * x.sin() + p[2] * x.cos(),
            ];
            let p = [
                p[0] * y.cos() + p[2] * y.sin(),
                p[1],
                p[2] * y.cos() - p[0] * y.sin(),
            ];
            [
                p[0] * z.cos() - p[1] * z.sin(),
                p[0] * z.sin() + p[1] * z.cos(),
                p[2],
            ]
        };
        Ok(Part {
            body,
            at: self.at,
            axes: [
                turn([1.0, 0.0, 0.0]),
                turn([0.0, 1.0, 0.0]),
                turn([0.0, 0.0, 1.0]),
            ],
            smooth: self.smoothness.unwrap_or(smooth).max(0.0),
            cut: self.cut,
        })
    }
}

fn sweep(args: &mut Args) -> Result<Mesh, String> {
    let Points(path) = args.required::<Points<3>>("path")?;
    let steps = args.get("path_steps", 1)?;
    let closed = args.get("closed", false)?;
    let radius = args.optional::<f64>("radius")?;
    let sides = args.get("sides", 12)?;
    let section = args.optional::<Points<2>>("section")?;
    let section_closed = args.get("section_closed", true)?;
    let scale = args.get("taper", vec![1.0])?;
    let twist = args.get("twist", 0.0)?;
    let caps = args.get("caps", true)?;
    args.finish(
        "path, path_steps, closed, radius, sides, section, section_closed, taper, twist, caps",
    )?;
    let section = match (section, radius) {
        (Some(section), None) => section.0,
        (None, radius) => mesh::circle(positive("radius", radius.unwrap_or(0.05))?, sides),
        (Some(_), Some(_)) => return Err("give either section or radius".into()),
    };
    let path = mesh::smooth_line(&path, steps, closed);
    if scale.is_empty() {
        return Err("taper needs at least one number".into());
    }
    // However many sizes are given, they spread evenly over the path.
    let scale: Vec<f64> = (0..path.len())
        .map(|index| {
            let place = index as f64 / (path.len() - 1).max(1) as f64 * (scale.len() - 1) as f64;
            let (low, share) = (place.floor() as usize, place.fract());
            let high = (low + 1).min(scale.len() - 1);
            scale[low] + (scale[high] - scale[low]) * share
        })
        .collect();
    mesh::sweep(&mesh::Sweep {
        path: &path,
        section: &section,
        section_closed,
        closed,
        caps,
        scale: &scale,
        twist,
    })
}

fn surface(args: &mut Args) -> Result<Mesh, String> {
    let constants = args.get("constants", HashMap::new())?;
    let mut formulas = [None, None, None];
    for (formula, key) in formulas.iter_mut().zip(["x", "y", "z"]) {
        if let Some(text) = args.optional::<Cow<str>>(key)? {
            let parsed = Formula::parse(&text, &["u", "v"], &constants);
            *formula = Some(parsed.map_err(|problem| format!("{key}: {problem}"))?);
        }
    }
    let u = args.get("u", [0.0, 1.0])?;
    let v = args.get("v", [0.0, 1.0])?;
    let segments = args.get("segments", Each::Same(64))?.all();
    let wrap = args.get("wrap", [false; 2])?;
    args.finish("x, y, z, u, v, segments, wrap, constants")?;
    if formulas.iter().all(Option::is_none) {
        return Err("give at least one of the formulas x, y and z".into());
    }
    mesh::surface(&mesh::Surface {
        formulas: formulas.each_ref().map(Option::as_ref),
        u,
        v,
        segments,
        wrap,
    })
}

/// A list of points, written as [[x,y,z], ...] or as one flat list of numbers.
#[derive(Debug, PartialEq)]
struct Points<const N: usize, T = Number<N>>(Vec<T>);

/// Points keep full precision until the mesh is built; finished meshes store f32.
type Number<const N: usize> = [f64; N];

/// One element of such a list: a number, or a point.
enum Element<const N: usize> {
    Number(f64),
    Point([f64; N]),
}

impl<'de, const N: usize> Deserialize<'de> for Element<N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read<const N: usize>;
        impl<'de, const N: usize> Visitor<'de> for Read<N> {
            type Value = Element<N>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a number or a point of {N} numbers")
            }
            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
                Ok(Element::Number(value))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(Element::Number(value as f64))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(Element::Number(value as f64))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut point = [0.0; N];
                for value in &mut point {
                    *value = seq
                        .next_element()?
                        .ok_or_else(|| A::Error::custom(format!("a point needs {N} numbers")))?;
                }
                if seq.next_element::<f64>()?.is_some() {
                    return Err(A::Error::custom(format!("a point has only {N} numbers")));
                }
                Ok(Element::Point(point))
            }
        }
        deserializer.deserialize_any(Read)
    }
}

/// Converts the numbers of a point on the fly, so that big lists are stored only once.
trait FromPoint<const N: usize> {
    fn from_point(point: [f64; N]) -> Self;
}

impl<const N: usize> FromPoint<N> for [f64; N] {
    fn from_point(point: [f64; N]) -> Self {
        point
    }
}

impl<const N: usize> FromPoint<N> for [f32; N] {
    fn from_point(point: [f64; N]) -> Self {
        point.map(|value| value as f32)
    }
}

impl<'de, const N: usize, T: FromPoint<N>> Deserialize<'de> for Points<N, T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read<const N: usize, T>(std::marker::PhantomData<T>);
        impl<'de, const N: usize, T: FromPoint<N>> Visitor<'de> for Read<N, T> {
            type Value = Points<N, T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a list of points with {N} numbers each")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut points = Vec::new();
                let (mut partial, mut filled) = ([0.0; N], 0);
                while let Some(element) = seq.next_element::<Element<N>>()? {
                    match element {
                        Element::Point(point) if filled == 0 => points.push(T::from_point(point)),
                        Element::Point(_) => {
                            return Err(A::Error::custom("points and single numbers are mixed"));
                        }
                        Element::Number(value) => {
                            partial[filled] = value;
                            filled += 1;
                            if filled == N {
                                points.push(T::from_point(partial));
                                filled = 0;
                            }
                        }
                    }
                }
                if filled > 0 {
                    let message = format!("the number of values is not a multiple of {N}");
                    return Err(A::Error::custom(message));
                }
                Ok(Points(points))
            }
        }
        deserializer.deserialize_seq(Read(std::marker::PhantomData))
    }
}

/// Faces as lists of vertex indices.
#[derive(Default, Debug, PartialEq)]
struct Faces {
    corners: Vec<i32>,
    starts: Vec<i32>,
}

impl<'de> Deserialize<'de> for Faces {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Reads one face straight into the list of corners.
        struct Face<'f>(&'f mut Vec<i32>);
        impl<'de> serde::de::DeserializeSeed<'de> for Face<'_> {
            type Value = ();
            fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                deserializer.deserialize_seq(self)
            }
        }
        impl<'de> Visitor<'de> for Face<'_> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a face as a list of vertex indices")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while let Some(index) = seq.next_element()? {
                    self.0.push(index);
                }
                Ok(())
            }
        }
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Faces;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of faces")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Faces, A::Error> {
                let mut faces = Faces::default();
                loop {
                    let start = faces.corners.len() as i32;
                    if seq.next_element_seed(Face(&mut faces.corners))?.is_none() {
                        return Ok(faces);
                    }
                    faces.starts.push(start);
                }
            }
        }
        deserializer.deserialize_seq(Read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn step(step: Value) -> Result<(Value, Vec<u8>), String> {
        let (params, body) = compile(&json!({ "steps": [step] }).to_string())?;
        let params: Value = serde_json::from_str(&params).unwrap();
        Ok((params["steps"][0].clone(), body))
    }

    #[test]
    fn the_fast_reading_matches_compile() {
        let same = |text: &str| assert_eq!(fast(text), Some(compile(text).unwrap()), "{text}");
        same(r#"{"steps":[{"op":"mesh","vertices":[0,0,0,1,0,0,0,1,0],"faces":[[0,1,2]]}]}"#);
        same(
            r#"{"steps":[{"op":"mesh","name":"a \"b\"","vertices":[[0,0,0],[1,0,0],[0,1,0]],"faces":[[0,1,2]],"edges":[[0,2]],"uvs":[[0,0],[1,0],[0,1]],"smooth":30}]}"#,
        );
        same(
            r#"{"steps":[{"op":"mesh","uvs":[[0,0],[1,0],[0,1]],"vertices":[[0,0,0],[1,0,0],[0,1,0]],"faces":[[0,1,2]]}]}"#,
        );
        same(r#"{"steps":[{"op":"edit",  "target":"Cube"}]}"#);
        same(
            r#"{"steps":[{"op":"mesh","faces":[[0,1,2],[1,3,2]],"vertices":[[0,0,0],[1,0,0],[0,1,0],[1,1,0]],"name":"a \"b\""},{"op":"view"}]}"#,
        );
        for bad in [
            r#"{"steps":[{"op":"mesh","vertices":[0,0,0,1]}]}"#,
            r#"{"steps":[{"op":"mesh","sizes":1}]}"#,
            r#"{"steps":[{"op":"box"}]}"#,
            r#"{"steps":[{"op":"mesh","vertices":[[]],"faces":[[0,1,2]]}]}"#,
            r#"{"steps":[{"op":"mesh","vertices":[[0,0,0]],"faces":[[0,1,3]]}]}"#,
        ] {
            assert_eq!(fast(bad), None, "{bad}");
        }
    }

    #[test]
    fn other_steps_pass_through_untouched() {
        let text = r#"{"steps":[{"op":"edit",  "target":"Cube"}],"label":"a \"b\""}"#;
        let (params, body) = compile(text).unwrap();
        assert_eq!(
            params,
            r#"{"steps":[{"op":"edit",  "target":"Cube"}],"label":"a \"b\""}"#
        );
        assert!(body.is_empty());
    }

    #[test]
    fn geometry_becomes_binary_and_common_keys_stay() {
        let (out, body) =
            step(json!({"op": "box", "size": [1, 2, 3], "name": "Leg", "location": [0, 0, 1]}))
                .unwrap();
        assert_eq!(out["op"], "mesh");
        assert_eq!(out["name"], "Leg");
        assert_eq!(out["location"], json!([0, 0, 1]));
        let data = &out["data"];
        assert_eq!(
            (data["vertices"].clone(), data["faces"].clone()),
            (json!(8), json!(6))
        );
        // 8 points, 24 corners, 6 faces, 24 UVs
        assert_eq!(body.len(), 8 * 12 + 24 * 4 + 6 * 4 + 24 * 8);
    }

    #[test]
    fn several_meshes_share_one_body() {
        let text = json!({"steps": [{"op": "box"}, {"op": "plane"}]}).to_string();
        let (params, body) = compile(&text).unwrap();
        let params: Value = serde_json::from_str(&params).unwrap();
        assert_eq!(params["steps"][1]["data"]["at"], 408);
        assert!(body.len() > 408);
    }

    #[test]
    fn every_shape_has_working_defaults() {
        for shape in [
            json!({"op": "box"}),
            json!({"op": "cylinder", "radius_top": 0}),
            json!({"op": "sphere"}),
            json!({"op": "sphere", "quads": 8}),
            json!({"op": "torus"}),
            json!({"op": "plane", "cuts": [4, 2]}),
            json!({"op": "lathe", "profile": [[0, 0], [1, 0], [0.5, 2]], "profile_steps": 4}),
            json!({"op": "sweep", "path": [[0, 0, 0], [0, 0, 1], [1, 0, 2]], "path_steps": 6, "taper": [1, 0.2]}),
            json!({"op": "loft", "sections": [[[0, 0, 0], [1, 0, 0], [0, 1, 0]], [[0, 0, 1], [1, 0, 1], [0, 1, 1]]]}),
            json!({"op": "extrude", "outline": [[0, 0], [1, 0], [0, 1]]}),
            json!({"op": "surface", "x": "cos(u)", "y": "sin(u)", "z": "v", "u": [0, 6.5], "wrap": [true, false]}),
            json!({"op": "blend", "parts": [{"shape": "sphere"}, {"shape": "capsule", "to": [1, 0, 0], "radius": 0.2}], "detail": 16}),
            json!({"op": "terrain", "height": "k*fbm(x, y, 4)", "constants": {"k": 2}}),
            json!({"op": "mesh", "vertices": [0, 0, 0, 1, 0, 0, 0, 1, 0], "faces": [[0, 1, 2]]}),
        ] {
            let (out, body) =
                step(shape.clone()).unwrap_or_else(|error| panic!("{shape}: {error}"));
            assert!(out["data"]["vertices"].as_u64().unwrap() >= 3);
            assert!(!body.is_empty());
        }
    }

    #[test]
    fn mistakes_name_the_step_and_the_key() {
        let problem = |value| step(value).unwrap_err();
        let unknown = problem(json!({"op": "box", "sizes": 2}));
        assert!(unknown.contains("step 0: box: unknown key \"sizes\"; it takes size, cuts"));
        assert!(problem(json!({"size": 2})).contains("\"op\" is missing"));
        assert!(problem(json!({"op": "lathe"})).contains("profile is missing"));
        let wrong = problem(json!({"op": "sphere", "radius": "big"}));
        assert!(wrong.contains("radius: invalid type") && !wrong.contains("line"));
        assert!(problem(json!({"op": "box", "size": -1})).contains("greater than 0"));
        let uneven = problem(json!({"op": "mesh", "vertices": [0, 0, 0, 1]}));
        assert!(uneven.contains("multiple of 3"));
        let range = problem(json!({"op": "mesh", "vertices": [[0, 0, 0]], "faces": [[0, 1, 2]]}));
        assert!(range.contains("vertex 1"));
    }

    #[test]
    fn uvs_can_be_given_per_vertex() {
        let triangle = json!({"op": "mesh", "vertices": [0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0],
            "faces": [[0, 1, 2], [1, 3, 2]], "uvs": [[0, 0], [1, 0], [0, 1], [1, 1]]});
        assert_eq!(step(triangle).unwrap().0["data"]["uvs"], 6);
    }

    #[test]
    fn a_taper_spreads_over_the_path() {
        let (out, body) = step(
            json!({"op": "sweep", "path": [[0, 0, 0], [0, 0, 1], [0, 0, 2]],
            "radius": 1, "sides": 4, "taper": [1, 3]}),
        )
        .unwrap();
        let count = out["data"]["vertices"].as_u64().unwrap() as usize;
        let xs: Vec<f32> = (0..count)
            .map(|i| f32::from_le_bytes(body[i * 12..i * 12 + 4].try_into().unwrap()))
            .collect();
        let widest = |ring: usize| {
            xs[ring * 4..ring * 4 + 4]
                .iter()
                .fold(0f32, |most, x| most.max(x.abs()))
        };
        assert!((widest(0) - 1.0).abs() < 1e-5);
        assert!((widest(1) - 2.0).abs() < 1e-5);
        assert!((widest(2) - 3.0).abs() < 1e-5);
    }
}
