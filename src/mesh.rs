//! Mesh data in the layout that Blender stores, and the functions that build it.
//!
//! Almost every shape here is a skin over a row of rings: a lathe turns a profile, a sweep
//! moves a section along a path, a loft joins given sections. `skin` gives all of them the
//! same clean quad topology, UVs and outward normals.

use crate::expr::Formula;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::num::NonZero;
use std::thread;

pub type Vec3 = [f64; 3];

/// Blender can hold more, but a request this large is a mistake in a formula or a count.
const MAX_VERTICES: usize = 16_000_000;

/// A hasher for the keys of the face check: they are a few small numbers, and SipHash costs more
/// than the rest of the check.
#[derive(Default)]
struct Quick(u64);

impl Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(word))
                .wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<[f32; 3]>,
    /// Vertex index of every face corner, face after face.
    pub corners: Vec<i32>,
    /// Index of the first corner of every face.
    pub starts: Vec<i32>,
    /// One coordinate per corner, or empty.
    pub uvs: Vec<[f32; 2]>,
    /// Loose edges, for meshes without faces.
    pub edges: Vec<[i32; 2]>,
    /// Shade smooth, with edges sharper than this many degrees kept hard.
    pub smooth: Option<f32>,
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn add_scaled(a: Vec3, b: Vec3, scale: f64) -> Vec3 {
    [
        a[0] + b[0] * scale,
        a[1] + b[1] * scale,
        a[2] + b[2] * scale,
    ]
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

pub fn normalized(a: Vec3) -> Option<Vec3> {
    let size = length(a);
    (size > 1e-12).then(|| a.map(|value| value / size))
}

pub fn check_count(count: usize) -> Result<(), String> {
    if count > MAX_VERTICES {
        return Err(format!(
            "{count} vertices are too many; the limit is {MAX_VERTICES}"
        ));
    }
    Ok(())
}

impl Mesh {
    pub fn face(&mut self, corners: &[i32], uvs: &[[f32; 2]]) {
        self.starts.push(self.corners.len() as i32);
        self.corners.extend_from_slice(corners);
        self.uvs.extend_from_slice(uvs);
    }

    fn face_range(&self, face: usize) -> std::ops::Range<usize> {
        let end = self
            .starts
            .get(face + 1)
            .map_or(self.corners.len(), |&end| end as usize);
        self.starts[face] as usize..end
    }

    /// Finds what Blender would reject or silently repair.
    pub fn check(&self) -> Result<(), String> {
        let count = self.vertices.len();
        if let Some(index) = self
            .vertices
            .iter()
            .position(|vertex| vertex.iter().any(|value| !value.is_finite()))
        {
            return Err(format!("vertex {index} is not a finite number"));
        }
        let missing = |index: &i32| usize::try_from(*index).map_or(true, |index| index >= count);
        for (index, edge) in self.edges.iter().enumerate() {
            if edge[0] == edge[1] || edge.iter().any(missing) {
                return Err(format!(
                    "edge {index} {edge:?} does not join two of the {count} vertices"
                ));
            }
        }
        // Triangles and quads, nearly all faces, are kept as four numbers on the stack.
        let mut small: HashMap<[i32; 4], usize, BuildHasherDefault<Quick>> =
            HashMap::with_capacity_and_hasher(self.starts.len(), BuildHasherDefault::default());
        let mut large: HashMap<Vec<i32>, usize> = HashMap::new();
        for face in 0..self.starts.len() {
            let corners = &self.corners[self.face_range(face)];
            if corners.len() < 3 {
                return Err(format!("face {face} has fewer than 3 corners"));
            }
            if let Some(bad) = corners.iter().find(|index| missing(index)) {
                return Err(format!(
                    "face {face} uses vertex {bad}, but there are only {count}, counted from 0"
                ));
            }
            let mut key = [-1; 4];
            let first = if corners.len() <= 4 {
                key[..corners.len()].copy_from_slice(corners);
                key.sort_unstable();
                if key
                    .windows(2)
                    .any(|pair| pair[0] >= 0 && pair[0] == pair[1])
                {
                    return Err(format!("face {face} {corners:?} uses a vertex twice"));
                }
                small.insert(key, face)
            } else {
                let mut sorted = corners.to_vec();
                sorted.sort_unstable();
                if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(format!("face {face} {corners:?} uses a vertex twice"));
                }
                large.insert(sorted, face)
            };
            if let Some(first) = first {
                return Err(format!("faces {first} and {face} have the same vertices"));
            }
        }
        Ok(())
    }

    fn flip(&mut self) {
        for face in 0..self.starts.len() {
            let range = self.face_range(face);
            self.corners[range.clone()].reverse();
            if !self.uvs.is_empty() {
                self.uvs[range].reverse();
            }
        }
    }

    /// Turns the faces so that their normals point away from the middle of the mesh.
    fn face_outward(&mut self) {
        let count = self.vertices.len().max(1) as f64;
        let mut middle = [0.0; 3];
        for vertex in &self.vertices {
            middle = add_scaled(middle, vertex.map(f64::from), 1.0 / count);
        }
        let place = |corner: i32| sub(self.vertices[corner as usize].map(f64::from), middle);
        let mut volume = 0.0;
        for face in 0..self.starts.len() {
            let corners = &self.corners[self.face_range(face)];
            let first = place(corners[0]);
            for pair in corners[1..].windows(2) {
                volume += dot(first, cross(place(pair[0]), place(pair[1])));
            }
        }
        if volume < 0.0 {
            self.flip();
        }
    }
}

/// How `skin` joins its rings.
#[derive(Clone, Copy, Default)]
struct Skin {
    /// The last point of a ring connects to its first.
    around: bool,
    /// The last ring connects to the first.
    along: bool,
    /// Close the two open ends with one face each.
    caps: bool,
}

/// Joins rings of `size` points each with quads. A ring whose points all coincide becomes a
/// single vertex with triangles around it. `across` and `along` give the UV coordinates; the
/// part that the mesh covers becomes 0 to 1.
fn skin(
    points: &[Vec3],
    size: usize,
    how: Skin,
    mut across: Vec<f64>,
    mut along: Vec<f64>,
) -> Result<Mesh, String> {
    let rings = points.len() / size;
    check_count(points.len())?;
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(points.len());
    mesh.corners.reserve(points.len() * 4);
    mesh.uvs.reserve(points.len() * 4);
    mesh.starts.reserve(points.len());

    let reach = points
        .iter()
        .flatten()
        .fold(0.0f64, |most, value| most.max(value.abs()));
    let mut index = Vec::with_capacity(points.len());
    let mut pole = Vec::with_capacity(rings);
    for ring in points.chunks_exact(size) {
        let is_pole = ring
            .iter()
            .all(|point| length(sub(*point, ring[0])) <= reach * 1e-7);
        pole.push(is_pole);
        for (place, point) in ring.iter().enumerate() {
            if place == 0 || !is_pole {
                mesh.vertices.push(point.map(|value| value as f32));
            }
            index.push(mesh.vertices.len() as i32 - 1);
        }
    }

    let columns = if how.around { size } else { size - 1 };
    let rows = if how.along { rings } else { rings - 1 };
    for (axis, steps) in [(&mut across, columns), (&mut along, rows)] {
        axis.truncate(steps + 1);
        let last = axis.last().copied().unwrap_or(0.0);
        if last > 0.0 {
            axis.iter_mut().for_each(|value| *value /= last);
        }
    }
    let uv = |i: usize, j: usize| [across[j] as f32, along[i] as f32];
    for i in 0..rows {
        let next = (i + 1) % rings;
        for j in 0..columns {
            let right = (j + 1) % size;
            let (a, b) = (index[i * size + j], index[i * size + right]);
            let (c, d) = (index[next * size + right], index[next * size + j]);
            let (ua, ub, uc, ud) = (uv(i, j), uv(i, j + 1), uv(i + 1, j + 1), uv(i + 1, j));
            match (pole[i], pole[next]) {
                (false, false) => mesh.face(&[a, b, c, d], &[ua, ub, uc, ud]),
                (true, false) => mesh.face(&[a, c, d], &[ua, uc, ud]),
                (false, true) => mesh.face(&[a, b, d], &[ua, ub, ud]),
                (true, true) => {}
            }
        }
    }
    if how.caps && how.around && !how.along && size >= 3 {
        for (ring, reverse) in [(0, true), (rings - 1, false)] {
            if pole[ring] {
                continue;
            }
            let range = ring * size..(ring + 1) * size;
            let mut corners = index[range.clone()].to_vec();
            let mut uvs = flat_uvs(&points[range]);
            if reverse {
                corners.reverse();
                uvs.reverse();
            }
            mesh.face(&corners, &uvs);
        }
    }
    Ok(mesh)
}

/// UVs for one flat face: its own plane, scaled to fit the unit square.
fn flat_uvs(ring: &[Vec3]) -> Vec<[f32; 2]> {
    let count = ring.len() as f64;
    let middle = ring
        .iter()
        .fold([0.0; 3], |sum, point| add_scaled(sum, *point, 1.0 / count));
    let mut normal = [0.0; 3];
    for (index, point) in ring.iter().enumerate() {
        let next = ring[(index + 1) % ring.len()];
        normal = add_scaled(normal, cross(sub(*point, middle), sub(next, middle)), 1.0);
    }
    let right = normalized(sub(ring[0], middle)).unwrap_or([1.0, 0.0, 0.0]);
    let up = normalized(cross(normal, right)).unwrap_or([0.0, 1.0, 0.0]);
    let flat: Vec<[f64; 2]> = ring
        .iter()
        .map(|point| {
            let offset = sub(*point, middle);
            [dot(offset, right), dot(offset, up)]
        })
        .collect();
    let reach = flat
        .iter()
        .flatten()
        .fold(1e-12f64, |most, value| most.max(value.abs()));
    flat.iter()
        .map(|point| point.map(|value| (0.5 + value / reach / 2.0) as f32))
        .collect()
}

/// 0, 1, 2 ... as UV positions for `count` equal steps.
fn even_steps(count: usize) -> Vec<f64> {
    (0..=count).map(|step| step as f64).collect()
}

/// Distance from the first point to each point, and back to the first at the end.
fn distances(points: &[Vec3]) -> Vec<f64> {
    let mut total = 0.0;
    let mut out = vec![0.0];
    for index in 0..points.len() {
        total += length(sub(points[(index + 1) % points.len()], points[index]));
        out.push(total);
    }
    out
}

/// Twice the signed area of a flat outline; positive when it runs counter-clockwise.
fn winding(outline: &[[f64; 2]]) -> f64 {
    outline
        .iter()
        .zip(outline.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum()
}

pub fn circle(radius: f64, sides: usize) -> Vec<[f64; 2]> {
    (0..sides.max(3))
        .map(|side| {
            let angle = std::f64::consts::TAU * side as f64 / sides.max(3) as f64;
            [radius * angle.cos(), radius * angle.sin()]
        })
        .collect()
}

/// A box of quads. Its sides are split into `cuts` parts along x, y and z.
pub fn cuboid(size: Vec3, cuts: [usize; 3]) -> Result<Mesh, String> {
    let cuts = cuts.map(|count| count.max(1));
    let face = |a: usize, b: usize| cuts[a].saturating_mul(cuts[b]).saturating_mul(2);
    check_count(
        face(0, 1)
            .saturating_add(face(1, 2))
            .saturating_add(face(0, 2)),
    )?;
    let mut mesh = Mesh::default();
    let mut known: HashMap<[usize; 3], i32> = HashMap::new();
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for far in [false, true] {
            // Counter-clockwise when seen from outside.
            let mut square = [[0, 0], [1, 0], [1, 1], [0, 1]];
            if !far {
                square.reverse();
            }
            for (j, i) in (0..cuts[v]).flat_map(|j| (0..cuts[u]).map(move |i| (j, i))) {
                let mut corners = [0; 4];
                let mut uvs = [[0.0; 2]; 4];
                for (corner, [du, dv]) in square.into_iter().enumerate() {
                    let mut cell = [0; 3];
                    cell[axis] = if far { cuts[axis] } else { 0 };
                    cell[u] = i + du;
                    cell[v] = j + dv;
                    corners[corner] = *known.entry(cell).or_insert_with(|| {
                        mesh.vertices.push(std::array::from_fn(|side| {
                            (size[side] * (cell[side] as f64 / cuts[side] as f64 - 0.5)) as f32
                        }));
                        mesh.vertices.len() as i32 - 1
                    });
                    uvs[corner] = [
                        ((i + du) as f64 / cuts[u] as f64) as f32,
                        ((j + dv) as f64 / cuts[v] as f64) as f32,
                    ];
                }
                mesh.face(&corners, &uvs);
            }
        }
    }
    Ok(mesh)
}

/// A sphere without poles: a subdivided cube blown up. Better than a UV sphere for sculpting.
pub fn cube_sphere(radius: f64, cuts: usize) -> Result<Mesh, String> {
    let mut mesh = cuboid([2.0; 3], [cuts; 3])?;
    for vertex in &mut mesh.vertices {
        // Equal angles instead of equal lengths keep the quads close to the same size.
        let bent = vertex.map(|value| (f64::from(value) * std::f64::consts::FRAC_PI_4).tan());
        let direction = normalized(bent).unwrap_or([0.0, 0.0, 1.0]);
        *vertex = direction.map(|value| (value * radius) as f32);
    }
    mesh.smooth = Some(180.0);
    Ok(mesh)
}

/// Turns a profile of [distance from the axis, height] points around z.
pub fn lathe(
    profile: &[[f64; 2]],
    segments: usize,
    degrees: f64,
    closed: bool,
    caps: bool,
) -> Result<Mesh, String> {
    if profile.len() < 2 {
        return Err("profile needs at least 2 points".into());
    }
    let segments = segments.max(3);
    let full = degrees.abs() >= 360.0 - 1e-9;
    let size = if full { segments } else { segments + 1 };
    check_count(profile.len().saturating_mul(size))?;
    let mut points = Vec::with_capacity(profile.len() * size);
    for [radius, height] in profile {
        for step in 0..size {
            let angle = degrees.to_radians() * step as f64 / segments as f64;
            points.push([radius * angle.cos(), radius * angle.sin(), *height]);
        }
    }
    let line: Vec<Vec3> = profile
        .iter()
        .map(|[radius, height]| [*radius, 0.0, *height])
        .collect();
    let how = Skin {
        around: full,
        along: closed,
        caps,
    };
    let mut mesh = skin(&points, size, how, even_steps(segments), distances(&line))?;
    mesh.face_outward();
    mesh.smooth = Some(40.0);
    Ok(mesh)
}

/// A direction for the section's x axis, at right angles to `tangent`.
fn any_normal(tangent: Vec3) -> Vec3 {
    // Prefer level sections: their y axis then points up on horizontal paths.
    let side = cross([0.0, 0.0, 1.0], tangent);
    if length(side) > 1e-4 {
        side.map(|value| value / length(side))
    } else {
        [1.0, 0.0, 0.0]
    }
}

/// Turns `vector` by the smallest rotation that takes the direction `from` to `to`.
fn transport(vector: Vec3, from: Vec3, to: Vec3) -> Vec3 {
    let axis = cross(from, to);
    let cosine = dot(from, to);
    if cosine < -0.999_999 {
        return vector; // a full turn back; any choice is as good
    }
    let turned = add_scaled(vector.map(|value| value * cosine), cross(axis, vector), 1.0);
    add_scaled(turned, axis, dot(axis, vector) / (1.0 + cosine))
}

pub struct Sweep<'a> {
    pub path: &'a [Vec3],
    pub section: &'a [[f64; 2]],
    pub section_closed: bool,
    pub closed: bool,
    pub caps: bool,
    /// Size of the section at each path point.
    pub scale: &'a [f64],
    /// Degrees that the section turns from the start to the end.
    pub twist: f64,
}

/// Moves a section along a path. Corners are mitred, so the thickness stays the same.
pub fn sweep(how: &Sweep) -> Result<Mesh, String> {
    let path = how.path;
    let count = path.len();
    if count < if how.closed { 3 } else { 2 } {
        return Err("path needs more points".into());
    }
    let size = how.section.len();
    if size < if how.section_closed { 3 } else { 2 } {
        return Err("section needs more points".into());
    }
    check_count(count.saturating_mul(size))?;

    let segments = if how.closed { count } else { count - 1 };
    let mut directions = Vec::with_capacity(segments);
    for index in 0..segments {
        let next = (index + 1) % count;
        let direction = normalized(sub(path[next], path[index]));
        directions.push(direction.ok_or(format!("path points {index} and {next} coincide"))?);
    }
    // One frame per segment, carried along without needless rotation.
    let mut normals = vec![any_normal(directions[0])];
    for index in 1..segments {
        let carried = transport(normals[index - 1], directions[index - 1], directions[index]);
        normals.push(carried);
    }
    // On a closed path the carried frame comes back turned; spread the difference evenly.
    let mut twist = how.twist.to_radians();
    if how.closed {
        let arrived = transport(
            normals[segments - 1],
            directions[segments - 1],
            directions[0],
        );
        let side = cross(directions[0], normals[0]);
        twist -= dot(arrived, side).atan2(dot(arrived, normals[0]));
    }
    let along = distances(path);
    let total = along[segments];

    let mut points = Vec::with_capacity(count * size);
    for index in 0..count {
        let after = index.min(segments - 1);
        let before = match index {
            0 if how.closed => segments - 1,
            _ => index.saturating_sub(1),
        };
        let frame = index.saturating_sub(1);
        let (direction, normal) = (directions[frame], normals[frame]);
        let side = cross(direction, normal);
        // The ring lies in the plane halfway between the two segments that meet here.
        let halfway = add_scaled(directions[before], directions[after], 1.0);
        let plane = normalized(halfway).unwrap_or(direction);
        let lean = dot(direction, plane).max(0.2);
        let (sine, cosine) = (twist * along[index] / total).sin_cos();
        for [x, y] in how.section {
            let (x, y) = (x * how.scale[index], y * how.scale[index]);
            let (x, y) = (x * cosine - y * sine, x * sine + y * cosine);
            let flat = add_scaled(normal.map(|value| value * x), side, y);
            let offset = add_scaled(flat, direction, -dot(flat, plane) / lean);
            points.push(add_scaled(path[index], offset, 1.0));
        }
    }
    let outline: Vec<Vec3> = how.section.iter().map(|[x, y]| [*x, *y, 0.0]).collect();
    let join = Skin {
        around: how.section_closed,
        along: how.closed,
        caps: how.caps,
    };
    let mut mesh = skin(&points, size, join, distances(&outline), along)?;
    // The section's direction decides; a bent tube does not have to enclose its own middle.
    if how.section_closed && winding(how.section) < 0.0 {
        mesh.flip();
    }
    mesh.smooth = Some(40.0);
    Ok(mesh)
}

/// Points spread evenly over the length of a line or a closed outline.
fn resample(points: &[Vec3], count: usize, closed: bool) -> Vec<Vec3> {
    let along = distances(points);
    let last = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    let steps = if closed { count } else { count - 1 };
    let mut segment = 0;
    (0..count)
        .map(|index| {
            let wanted = along[last] * index as f64 / steps.max(1) as f64;
            while segment + 1 < last && along[segment + 1] < wanted {
                segment += 1;
            }
            let span = along[segment + 1] - along[segment];
            let share = if span > 0.0 {
                ((wanted - along[segment]) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (a, b) = (points[segment], points[(segment + 1) % points.len()]);
            add_scaled(a, sub(b, a), share)
        })
        .collect()
}

/// A Catmull-Rom curve through the points, with `steps` pieces between neighbours.
pub fn smooth_line(points: &[Vec3], steps: usize, closed: bool) -> Vec<Vec3> {
    let count = points.len();
    if steps < 2 || count < 3 {
        return points.to_vec();
    }
    let at = |index: isize| {
        let beyond = |end: usize, inner: usize| {
            add_scaled(points[end], sub(points[end], points[inner]), 1.0)
        };
        match index {
            _ if closed => points[index.rem_euclid(count as isize) as usize],
            ..0 => beyond(0, 1),
            _ if index >= count as isize => beyond(count - 1, count - 2),
            _ => points[index as usize],
        }
    };
    let segments = if closed { count } else { count - 1 };
    let mut out = Vec::with_capacity(segments * steps + 1);
    for segment in 0..segments as isize {
        let around = [-1, 0, 1, 2].map(|offset| at(segment + offset));
        for step in 0..steps {
            let t = step as f64 / steps as f64;
            let weights = [
                -0.5 * t + t * t - 0.5 * t * t * t,
                1.0 - 2.5 * t * t + 1.5 * t * t * t,
                0.5 * t + 2.0 * t * t - 1.5 * t * t * t,
                -0.5 * t * t + 0.5 * t * t * t,
            ];
            let blend = around.iter().zip(weights);
            out.push(blend.fold([0.0; 3], |sum, (point, weight)| {
                add_scaled(sum, *point, weight)
            }));
        }
    }
    if !closed {
        out.push(points[count - 1]);
    }
    out
}

/// Joins cross-sections. Sections with different numbers of points are evened out, and
/// `steps` above 1 adds sections in between, on a smooth curve.
pub fn loft(
    sections: &[Vec<Vec3>],
    around: bool,
    along: bool,
    caps: bool,
    steps: usize,
) -> Result<Mesh, String> {
    if sections.len() < 2 {
        return Err("sections needs at least 2 cross-sections".into());
    }
    if let Some(index) = sections.iter().position(Vec::is_empty) {
        return Err(format!("section {index} is empty"));
    }
    let size = sections.iter().map(Vec::len).max().unwrap_or(0);
    if size < if around { 3 } else { 2 } {
        return Err("sections need more points".into());
    }
    let steps = steps.max(1);
    check_count(sections.len().saturating_mul(size).saturating_mul(steps))?;
    let even: Vec<Vec<Vec3>> = sections
        .iter()
        .map(|section| match section.len() {
            1 => vec![section[0]; size], // a tip
            count if count == size => section.clone(),
            _ => resample(section, size, around),
        })
        .collect();
    let columns: Vec<Vec<Vec3>> = (0..size)
        .map(|column| {
            let line: Vec<Vec3> = even.iter().map(|section| section[column]).collect();
            smooth_line(&line, steps, along)
        })
        .collect();
    let points: Vec<Vec3> = (0..columns[0].len())
        .flat_map(|ring| columns.iter().map(move |column| column[ring]))
        .collect();
    // The widest section gives the UVs their spacing; a tip would collapse them.
    let widest = even
        .iter()
        .map(|section| distances(section))
        .max_by(|a, b| a[size].total_cmp(&b[size]))
        .unwrap_or_default();
    let how = Skin {
        around,
        along,
        caps,
    };
    let mut mesh = skin(&points, size, how, widest, distances(&columns[0]))?;
    if around {
        mesh.face_outward();
    }
    mesh.smooth = Some(40.0);
    Ok(mesh)
}

/// Raises a flat outline to a solid. `taper` scales the top around the outline's middle.
pub fn extrude(outline: &[[f64; 2]], height: f64, taper: f64) -> Result<Mesh, String> {
    if outline.len() < 3 {
        return Err("outline needs at least 3 points".into());
    }
    let count = outline.len() as f64;
    let middle = outline.iter().fold([0.0; 2], |sum, point| {
        [sum[0] + point[0] / count, sum[1] + point[1] / count]
    });
    let mut points: Vec<Vec3> = outline.iter().map(|[x, y]| [*x, *y, 0.0]).collect();
    let line = distances(&points);
    points.extend(outline.iter().map(|[x, y]| {
        [
            middle[0] + (x - middle[0]) * taper,
            middle[1] + (y - middle[1]) * taper,
            height,
        ]
    }));
    let how = Skin {
        around: true,
        along: false,
        caps: true,
    };
    let mut mesh = skin(&points, outline.len(), how, line, vec![0.0, 1.0])?;
    if (winding(outline) < 0.0) != (height < 0.0) {
        mesh.flip();
    }
    Ok(mesh)
}

/// A grid of points, each computed from its (u, v) by formulas.
pub struct Surface<'a> {
    pub formulas: [Option<&'a Formula>; 3],
    pub u: [f64; 2],
    pub v: [f64; 2],
    pub segments: [usize; 2],
    pub wrap: [bool; 2],
}

impl Surface<'_> {
    fn parameters(&self, i: usize, j: usize) -> [f64; 2] {
        let share = |index: usize, axis: usize| index as f64 / self.segments[axis].max(1) as f64;
        [
            self.u[0] + (self.u[1] - self.u[0]) * share(j, 0),
            self.v[0] + (self.v[1] - self.v[0]) * share(i, 1),
        ]
    }
}

/// Without a formula, x is u, y is v and z is 0.
pub fn surface(how: &Surface) -> Result<Mesh, String> {
    let segments = how.segments.map(|count| count.max(1));
    let size = segments[0] + usize::from(!how.wrap[0]);
    let rings = segments[1] + usize::from(!how.wrap[1]);
    check_count(size.saturating_mul(rings))?;
    let mut points = vec![[0.0; 3]; size * rings];
    let threads = match points.len() {
        ..20_000 => 1,
        _ => thread::available_parallelism().map_or(1, NonZero::get),
    };
    let share = rings.div_ceil(threads);
    thread::scope(|scope| {
        for (part, rows) in points.chunks_mut(share * size).enumerate() {
            scope.spawn(move || {
                let mut stacks = how.formulas.map(|formula| formula.map(Formula::stack));
                for (offset, point) in rows.iter_mut().enumerate() {
                    let [u, v] = how.parameters(part * share + offset / size, offset % size);
                    *point = [u, v, 0.0];
                    for axis in 0..3 {
                        if let (Some(formula), Some(stack)) =
                            (how.formulas[axis], &mut stacks[axis])
                        {
                            point[axis] = formula.eval(&[u, v], stack);
                        }
                    }
                }
            });
        }
    });
    if let Some(bad) = points
        .iter()
        .position(|point| point.iter().any(|value| !value.is_finite()))
    {
        let [u, v] = how.parameters(bad / size, bad % size);
        return Err(format!("the formula has no finite value at ({u}, {v})"));
    }
    let join = Skin {
        around: how.wrap[0],
        along: how.wrap[1],
        caps: false,
    };
    let mut mesh = skin(
        &points,
        size,
        join,
        even_steps(segments[0]),
        even_steps(segments[1]),
    )?;
    if how.wrap[0] || how.wrap[1] {
        mesh.face_outward();
    }
    mesh.smooth = Some(60.0);
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Volume enclosed by a closed mesh; positive when all normals point outward.
    fn volume(mesh: &Mesh) -> f64 {
        let place = |corner: i32| mesh.vertices[corner as usize].map(f64::from);
        (0..mesh.starts.len())
            .map(|face| {
                let corners = &mesh.corners[mesh.face_range(face)];
                corners[1..]
                    .windows(2)
                    .map(|pair| dot(place(corners[0]), cross(place(pair[0]), place(pair[1]))) / 6.0)
                    .sum::<f64>()
            })
            .sum()
    }

    /// Every edge of a closed surface belongs to two faces that run along it in opposite
    /// directions.
    fn assert_closed(mesh: &Mesh) {
        mesh.check().unwrap();
        assert_eq!(mesh.uvs.len(), mesh.corners.len());
        let mut edges: HashMap<(i32, i32), i32> = HashMap::new();
        for face in 0..mesh.starts.len() {
            let corners = &mesh.corners[mesh.face_range(face)];
            for (index, &a) in corners.iter().enumerate() {
                let b = corners[(index + 1) % corners.len()];
                *edges.entry((a, b)).or_default() += 1;
            }
        }
        for (&(a, b), &count) in &edges {
            assert_eq!((count, edges.get(&(b, a))), (1, Some(&1)), "edge {a}-{b}");
        }
    }

    #[test]
    fn a_box_is_closed_and_has_its_volume() {
        for cuts in [[1, 1, 1], [3, 2, 5]] {
            let mesh = cuboid([2.0, 3.0, 4.0], cuts).unwrap();
            assert_closed(&mesh);
            assert!((volume(&mesh) - 24.0).abs() < 1e-5);
        }
    }

    #[test]
    fn a_cube_sphere_is_round() {
        let mesh = cube_sphere(2.0, 16).unwrap();
        assert_closed(&mesh);
        assert_eq!(mesh.starts.len(), 6 * 16 * 16);
        let exact = 4.0 / 3.0 * std::f64::consts::PI * 8.0;
        assert!((volume(&mesh) - exact).abs() < 0.3);
    }

    #[test]
    fn a_lathe_faces_outward_in_either_direction() {
        let up = [[0.0, 0.0], [1.0, 0.0], [1.0, 2.0], [0.0, 2.0]];
        let down: Vec<[f64; 2]> = up.iter().rev().copied().collect();
        for profile in [&up[..], &down[..]] {
            let mesh = lathe(profile, 64, 360.0, false, true).unwrap();
            assert_closed(&mesh);
            assert!((volume(&mesh) - std::f64::consts::TAU).abs() < 0.02);
        }
    }

    #[test]
    fn a_lathe_closes_its_ends_or_its_profile() {
        let cone = lathe(&[[1.0, 0.0], [0.5, 1.0]], 32, 360.0, false, true).unwrap();
        assert_closed(&cone);
        let ring: Vec<[f64; 2]> = circle(0.25, 12)
            .iter()
            .map(|[x, y]| [x + 1.0, *y])
            .collect();
        let torus = lathe(&ring, 48, 360.0, true, false).unwrap();
        assert_closed(&torus);
        assert!(volume(&torus) > 0.0);
    }

    #[test]
    fn a_sweep_keeps_its_thickness_around_corners() {
        let square = [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]];
        let path = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0]];
        let how = Sweep {
            path: &path,
            section: &square,
            section_closed: true,
            closed: false,
            caps: true,
            scale: &[1.0; 3],
            twist: 0.0,
        };
        let mesh = sweep(&how).unwrap();
        assert_closed(&mesh);
        assert!((volume(&mesh) - 4.0 * 0.04).abs() < 1e-6);
        let backwards: Vec<[f64; 2]> = square.iter().rev().copied().collect();
        let mesh = sweep(&Sweep {
            section: &backwards,
            ..how
        })
        .unwrap();
        assert!(volume(&mesh) > 0.0);
    }

    #[test]
    fn a_closed_sweep_meets_itself() {
        // Not flat, so the carried frame comes back turned.
        let path: Vec<Vec3> = (0..40)
            .map(|step| {
                let angle = std::f64::consts::TAU * f64::from(step) / 40.0;
                [
                    angle.cos(),
                    angle.sin(),
                    0.5 * (angle * 2.0 + 0.3).sin() + 0.2 * angle.cos(),
                ]
            })
            .collect();
        let how = Sweep {
            path: &path,
            section: &circle(0.1, 8),
            section_closed: true,
            closed: true,
            caps: false,
            scale: &[1.0; 40],
            twist: 0.0,
        };
        let mesh = sweep(&how).unwrap();
        assert_closed(&mesh);
        // Neighbouring rings stay aligned, also across the place where the path closes.
        let widest = |ring: usize| {
            (0..8)
                .map(|side| {
                    let a = mesh.vertices[ring * 8 + side].map(f64::from);
                    let b = mesh.vertices[(ring + 1) % 40 * 8 + side].map(f64::from);
                    length(sub(a, b))
                })
                .fold(0.0, f64::max)
        };
        let gaps: Vec<f64> = (0..40).map(widest).collect();
        assert!(
            gaps[39] < gaps[..39].iter().copied().fold(0.0, f64::max) * 1.2,
            "{gaps:?}"
        );
    }

    #[test]
    fn a_loft_evens_out_its_sections() {
        let ring = |sides: usize, z: f64| -> Vec<Vec3> {
            circle(1.0, sides)
                .iter()
                .map(|[x, y]| [*x, *y, z])
                .collect()
        };
        let sections = [ring(24, 0.0), ring(16, 1.0), vec![[0.0, 0.0, 2.0]]];
        let mesh = loft(&sections, true, false, true, 4).unwrap();
        assert_closed(&mesh);
        assert!(volume(&mesh) > 3.0);
    }

    #[test]
    fn uvs_fill_the_square_on_open_and_closed_skins() {
        let line = |z: f64| vec![[0.0, 0.0, z], [1.0, 0.5, z], [2.0, 0.0, z]];
        let path = [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 2.0]];
        let strip = Sweep {
            path: &path,
            section: &[[-0.5, 0.0], [0.5, 0.0]],
            section_closed: false,
            closed: false,
            caps: false,
            scale: &[1.0; 3],
            twist: 0.0,
        };
        for mesh in [
            loft(&[line(0.0), line(3.0)], false, false, false, 1).unwrap(),
            loft(&[line(0.0), line(3.0)], true, false, false, 2).unwrap(),
            sweep(&strip).unwrap(),
            lathe(&[[1.0, 0.0], [0.5, 2.0]], 8, 360.0, false, false).unwrap(),
        ] {
            for axis in 0..2 {
                let values = mesh.uvs.iter().map(|uv| uv[axis]);
                assert_eq!(values.clone().fold(f32::MAX, f32::min), 0.0);
                assert_eq!(values.fold(f32::MIN, f32::max), 1.0);
            }
        }
    }

    #[test]
    fn an_outline_works_in_both_directions() {
        let shape = [
            [0.0, 0.0],
            [3.0, 0.0],
            [3.0, 1.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [0.0, 3.0],
        ];
        let reversed: Vec<[f64; 2]> = shape.iter().rev().copied().collect();
        for outline in [&shape[..], &reversed[..]] {
            for height in [2.0, -2.0] {
                let mesh = extrude(outline, height, 1.0).unwrap();
                assert_closed(&mesh);
                assert!((volume(&mesh) - 10.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn a_surface_follows_its_formula() {
        let constants = HashMap::new();
        let z = Formula::parse("x * y", &["x", "y"], &constants).unwrap();
        let how = Surface {
            formulas: [None, None, Some(&z)],
            u: [0.0, 1.0],
            v: [0.0, 2.0],
            segments: [200, 300],
            wrap: [false; 2],
        };
        let mesh = surface(&how).unwrap();
        assert_eq!(mesh.vertices.len(), 201 * 301);
        assert_eq!(mesh.starts.len(), 200 * 300);
        assert_eq!(mesh.vertices[201 * 301 - 1], [1.0, 2.0, 2.0]);
        mesh.check().unwrap();
        let bad = Formula::parse("1 / x", &["x", "y"], &constants).unwrap();
        let problem = surface(&Surface {
            formulas: [None, None, Some(&bad)],
            ..how
        });
        assert!(problem.unwrap_err().contains("(0, 0)"));
    }

    #[test]
    fn bad_meshes_are_explained() {
        let mut mesh = Mesh {
            vertices: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            ..Mesh::default()
        };
        mesh.face(&[0, 1, 3], &[]);
        assert!(mesh.check().unwrap_err().contains("vertex 3"));
        mesh.corners[2] = 1;
        assert!(mesh.check().unwrap_err().contains("twice"));
        mesh.corners[2] = 2;
        mesh.check().unwrap();
        mesh.face(&[2, 0, 1], &[]);
        assert!(mesh.check().unwrap_err().contains("same vertices"));
    }
}
