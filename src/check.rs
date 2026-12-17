//! Examines a mesh the way a modeller would before handing it on, and says how to repair it.
//!
//! Every finding comes with a few places, because a model cannot select an edge by number but
//! can ask for the one nearest to a point.

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::thread;

type Point = [f32; 3];
type Cell = [i64; 3];

/// Places listed for each finding.
const PLACES: usize = 3;
/// Vertices closer than this share of the size of the mesh count as one.
const SAME_PLACE: f32 = 1e-5;
/// Triangles longer than this many times their width shade and deform badly.
const SLIVER: f32 = 100.0;
/// A triangle with more than this many times the area of the middle face of its mesh is far larger
/// than the rest: it lights and deforms differently from its neighbours. Faces are compared by
/// area, but only triangles are asked, because a flat panel between bevels is a quad that is a
/// thousand times larger than the bevel strips beside it, and that is fine. In the example models
/// no triangle comes near four times; a mesh of one face has nothing to be larger than.
const OVERSIZED: f32 = 100.0;

pub struct Arrays<'a> {
    pub vertices: &'a [Point],
    pub corners: &'a [u32],
    /// First corner of each face.
    pub starts: &'a [u32],
    /// Edges without a face.
    pub loose_edges: usize,
}

/// Counts something and remembers where the first ones are.
#[derive(Default)]
struct Finding {
    count: usize,
    places: Vec<Point>,
}

impl Finding {
    fn note(&mut self, place: impl FnOnce() -> Point) {
        self.count += 1;
        if self.places.len() < PLACES {
            self.places.push(place());
        }
    }
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: Point) -> f32 {
    dot(a, a).sqrt()
}

fn middle(points: impl Iterator<Item = Point>) -> Point {
    let mut sum = [0.0; 3];
    let mut count = 0.0f32;
    for point in points {
        count += 1.0;
        (0..3).for_each(|axis| sum[axis] += point[axis]);
    }
    sum.map(|part| part / count.max(1.0))
}

/// Two digits are enough for a tolerance and shorter to read.
fn round_up(value: f64) -> f64 {
    let digit = 10f64.powf(value.log10().floor() - 1.0);
    format!("{:.1e}", (value / digit).ceil() * digit)
        .parse()
        .unwrap_or(value)
}

/// Groups of connected vertices.
struct Parts(Vec<u32>);

impl Parts {
    fn find(&mut self, mut vertex: u32) -> u32 {
        while self.0[vertex as usize] != vertex {
            let above = self.0[self.0[vertex as usize] as usize];
            self.0[vertex as usize] = above;
            vertex = above;
        }
        vertex
    }

    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b) as usize] = a.min(b);
    }
}

impl Arrays<'_> {
    fn face(&self, index: usize) -> &[u32] {
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.corners.len(), |end| *end as usize);
        &self.corners[self.starts[index] as usize..end]
    }

    fn at(&self, vertex: u32) -> Point {
        self.vertices[vertex as usize]
    }

    /// Twice the area, in the direction of the normal (Newell's method).
    fn normal(&self, face: &[u32]) -> Point {
        let origin = self.at(face[0]);
        let mut sum = [0.0; 3];
        for pair in face[1..].windows(2) {
            let part = cross(sub(self.at(pair[0]), origin), sub(self.at(pair[1]), origin));
            (0..3).for_each(|axis| sum[axis] += part[axis]);
        }
        sum
    }

    fn valid(&self) -> bool {
        let sizes = self.starts.windows(2).all(|pair| pair[0] < pair[1]);
        let last = self
            .starts
            .last()
            .is_none_or(|last| (*last as usize) < self.corners.len());
        sizes
            && last
            && self
                .corners
                .iter()
                .all(|corner| (*corner as usize) < self.vertices.len())
    }

    /// The report, with entries only for what there is to say.
    pub fn report(&self) -> Result<Value, String> {
        if !self.valid() {
            return Err("Blender sent a damaged mesh".into());
        }
        let faces = self.starts.len();
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for point in self.vertices {
            for axis in 0..3 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
        let size = length(sub(high, low)).max(f32::MIN_POSITIVE);

        let mut parts = Parts((0..self.vertices.len() as u32).collect());
        let mut used = vec![false; self.vertices.len()];
        // (smaller vertex, larger vertex, runs from small to large, face)
        let mut edges: Vec<(u64, bool)> = Vec::with_capacity(self.corners.len());
        let (mut triangles, mut quads, mut ngons) = (0, 0, 0);
        let (mut empty, mut slivers) = (Finding::default(), Finding::default());
        let mut areas: Vec<f32> = Vec::with_capacity(faces);
        let mut triangle_areas: Vec<(f32, u32)> = Vec::new();
        let mut volumes: HashMap<u32, f64> = HashMap::new();
        let spot = size * SAME_PLACE * 4.0;
        let mut spots: Vec<(Cell, u32)> = Vec::with_capacity(faces);
        for index in 0..faces {
            let face = self.face(index);
            match face.len() {
                3 => triangles += 1,
                4 => quads += 1,
                _ => ngons += 1,
            }
            let mut longest = 0.0f32;
            for (corner, &from) in face.iter().enumerate() {
                let to = face[(corner + 1) % face.len()];
                used[from as usize] = true;
                let key = u64::from(from.min(to)) << 32 | u64::from(from.max(to));
                edges.push((key, from < to));
                longest = longest.max(length(sub(self.at(to), self.at(from))));
            }
            let center = || middle(face.iter().map(|corner| self.at(*corner)));
            let normal = self.normal(face);
            let area = length(normal) / 2.0;
            if area <= size * size * 1e-12 {
                empty.note(center);
                continue;
            }
            // Long quads are fine: every bevel along a board makes some.
            if face.len() == 3 && longest * longest > SLIVER * 2.0 * area {
                slivers.note(center);
            }
            areas.push(area);
            if face.len() == 3 {
                triangle_areas.push((area, index as u32));
            }
            let cell = center().map(|part| (part / spot).round() as i64);
            spots.push((cell, index as u32));
        }
        let mut oversized = Finding::default();
        if !areas.is_empty() {
            let half = areas.len() / 2;
            let (_, typical, _) = areas.select_nth_unstable_by(half, f32::total_cmp);
            let limit = *typical * OVERSIZED;
            for &(_, index) in triangle_areas.iter().filter(|(area, _)| *area > limit) {
                oversized.note(|| middle(self.face(index as usize).iter().map(|c| self.at(*c))));
            }
        }
        spots.sort_unstable();
        let mut overlapping = Finding::default();
        for pair in spots.windows(2).filter(|pair| pair[0].0 == pair[1].0) {
            let [a, b] = [pair[0].1, pair[1].1].map(|index| self.face(index as usize));
            let (first, second) = (self.normal(a), self.normal(b));
            let parallel = dot(first, second).abs() > 0.999 * length(first) * length(second);
            if parallel && a.len() == b.len() {
                overlapping.note(|| middle(a.iter().map(|corner| self.at(*corner))));
            }
        }
        for &(key, _) in &edges {
            parts.join((key >> 32) as u32, key as u32);
        }
        for index in 0..faces {
            let face = self.face(index);
            let part = parts.find(face[0]);
            let sixfold: f64 = face[1..]
                .windows(2)
                .map(|pair| {
                    let [a, b, c] =
                        [face[0], pair[0], pair[1]].map(|corner| sub(self.at(corner), low));
                    f64::from(dot(a, cross(b, c)))
                })
                .sum();
            *volumes.entry(part).or_default() += sixfold;
        }

        edges.sort_unstable();
        let (mut open, mut crowded, mut flipped) =
            (Finding::default(), Finding::default(), Finding::default());
        let mut rims = Parts((0..self.vertices.len() as u32).collect());
        let mut on_rim = Vec::new();
        for same in edges.chunk_by(|a, b| a.0 == b.0) {
            let ends = [(same[0].0 >> 32) as u32, same[0].0 as u32];
            let center = || middle(ends.iter().map(|end| self.at(*end)));
            match same {
                [_] => {
                    open.note(center);
                    rims.join(ends[0], ends[1]);
                    on_rim.push(ends[0]);
                    volumes.remove(&parts.find(ends[0])); // only a closed part has an inside
                }
                [a, b] if a.1 == b.1 => flipped.note(center),
                [_, _] => {}
                _ => {
                    crowded.note(center);
                    volumes.remove(&parts.find(ends[0]));
                }
            }
        }
        let mut holes: Vec<u32> = on_rim.iter().map(|end| rims.find(*end)).collect();
        holes.sort_unstable();
        holes.dedup();
        let inside_out = volumes.values().filter(|volume| **volume < 0.0).count();
        let mut heads: Vec<u32> = (0..self.vertices.len() as u32)
            .filter(|vertex| used[*vertex as usize])
            .map(|vertex| parts.find(vertex))
            .collect();
        heads.sort_unstable();
        heads.dedup();
        let mut loose = Finding::default();
        for (vertex, _) in used.iter().enumerate().filter(|(_, used)| !**used) {
            loose.note(|| self.vertices[vertex]);
        }
        let (doubles, unmatched) = self.twins(size);

        let mut report = Map::new();
        let mut fixes: Vec<Value> = Vec::new();
        let mut advice: Vec<&str> = Vec::new();
        for (name, count) in [
            ("vertices", self.vertices.len()),
            ("faces", faces),
            ("triangles", triangles),
            ("quads", quads),
            ("ngons", ngons),
            ("parts", heads.len()),
            ("holes", holes.len()),
        ] {
            if count > 0 || name == "faces" {
                report.insert(name.into(), count.into());
            }
        }
        let mut add = |name: &str, finding: &Finding| {
            if finding.count > 0 {
                let places: Vec<Value> = finding
                    .places
                    .iter()
                    .map(|place| {
                        place
                            .map(|part| (f64::from(part) * 1e4).round() / 1e4)
                            .into()
                    })
                    .collect();
                let entry = json!({ "count": finding.count, "near": places });
                report.insert(name.into(), entry);
            }
            finding.count > 0
        };
        if add("double_vertices", &doubles) {
            let distance = round_up(f64::from(size * SAME_PLACE));
            fixes.push(
                json!({ "op": "remove_doubles", "on": { "verts": "all" }, "dist": distance }),
            );
        }
        if add("empty_faces", &empty) {
            let distance = round_up(f64::from(size * SAME_PLACE));
            fixes.push(
                json!({ "op": "dissolve_degenerate", "on": { "edges": "all" }, "dist": distance }),
            );
        }
        if add("flipped_neighbours", &flipped) | (inside_out > 0) {
            fixes.push(json!({ "op": "recalc_face_normals", "on": { "faces": "all" } }));
        }
        if add("overlapping_faces", &overlapping) {
            advice.push("overlapping_faces flicker: delete one of each pair");
        }
        if add("edges_with_3_or_more_faces", &crowded) {
            advice.push("edges_with_3_or_more_faces: delete the faces inside the shape");
        }
        if add("open_edges", &open) {
            advice.push(
                "open_edges: right for cloth, leaves and planes; a solid needs {\"op\":\"holes_fill\",\
                 \"on\":{\"edges\":\"all\"},\"sides\":0}",
            );
        }
        if add("slivers", &slivers) {
            advice.push("slivers are needle-thin triangles and shade badly: dissolve an edge");
        }
        if add("oversized_triangles", &oversized) {
            advice.push(
                "oversized_triangles are far larger than the rest of the mesh and light and deform \
                 differently: subdivide them, unless they are meant as flat panels",
            );
        }
        if add("loose_vertices", &loose) | (self.loose_edges > 0) {
            advice.push("loose_vertices and loose_edges are not rendered: delete them if unwanted");
        }
        if unmatched.count > 0 {
            add("not_mirrored_in_x", &unmatched);
            advice.push("not_mirrored_in_x: vertices without a twin, though the rest is symmetric");
        }
        if self.loose_edges > 0 {
            report.insert("loose_edges".into(), self.loose_edges.into());
        }
        if inside_out > 0 {
            report.insert("parts_inside_out".into(), inside_out.into());
        }
        if !fixes.is_empty() {
            report.insert("fix".into(), json!({ "op": "bmesh", "do": fixes }));
        }
        if !advice.is_empty() {
            report.insert("advice".into(), advice.into());
        }
        Ok(report.into())
    }

    /// Vertices at the same place as another, and vertices without a mirror image across x = 0.
    /// The second list stays empty unless the mesh is nearly symmetric.
    fn twins(&self, size: f32) -> (Finding, Finding) {
        let reach = size * SAME_PLACE;
        // Wide enough that a neighbour is mostly in the same cell, small enough to hold few.
        let cell = |point: Point| point.map(|part| (part / (32.0 * reach)).floor() as i64);
        let mut order: Vec<(Cell, u32)> = self
            .vertices
            .iter()
            .enumerate()
            .map(|(index, point)| (cell(*point), index as u32))
            .collect();
        order.sort_unstable();
        // Whether a vertex before `limit` lies there.
        let taken = |point: Point, limit: u32| {
            let low = cell(point.map(|part| part - reach));
            let high = cell(point.map(|part| part + reach));
            (low[0]..=high[0]).any(|x| {
                (low[1]..=high[1]).any(|y| {
                    let from = order.partition_point(|(cell, _)| *cell < [x, y, low[2]]);
                    order[from..]
                        .iter()
                        .take_while(|(cell, _)| *cell <= [x, y, high[2]])
                        .any(|(_, other)| {
                            *other < limit && length(sub(self.at(*other), point)) <= reach
                        })
                })
            })
        };
        let count = self.vertices.len();
        let share = count
            .div_ceil(thread::available_parallelism().map_or(1, usize::from))
            .max(1);
        // For each vertex: is it a double, has it no twin?
        let mut answers = vec![(false, false); count];
        thread::scope(|scope| {
            for (number, answers) in answers.chunks_mut(share).enumerate() {
                let taken = &taken;
                scope.spawn(move || {
                    for (place, answer) in answers.iter_mut().enumerate() {
                        let index = (number * share + place) as u32;
                        let point = self.at(index);
                        let mirrored = [-point[0], point[1], point[2]];
                        *answer = (taken(point, index), !taken(mirrored, u32::MAX));
                    }
                });
            }
        });
        let (mut doubles, mut unmatched) = (Finding::default(), Finding::default());
        for (&point, (double, lonely)) in self.vertices.iter().zip(answers) {
            if double {
                doubles.note(|| point);
            }
            if lonely {
                unmatched.note(|| point);
            }
        }
        if unmatched.count * 10 > self.vertices.len() {
            unmatched = Finding::default();
        }
        (doubles, unmatched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::cuboid;

    fn examine(vertices: &[Point], faces: &[&[u32]]) -> Value {
        let corners: Vec<u32> = faces.concat();
        let mut next = 0;
        let starts: Vec<u32> = faces
            .iter()
            .map(|face| {
                next += face.len() as u32;
                next - face.len() as u32
            })
            .collect();
        let arrays = Arrays {
            vertices,
            corners: &corners,
            starts: &starts,
            loose_edges: 0,
        };
        arrays.report().unwrap()
    }

    const CUBE: [Point; 8] = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];
    const SIDES: [&[u32]; 6] = [
        &[0, 3, 2, 1],
        &[4, 5, 6, 7],
        &[0, 1, 5, 4],
        &[1, 2, 6, 5],
        &[2, 3, 7, 6],
        &[3, 0, 4, 7],
    ];

    #[test]
    fn a_good_mesh_has_nothing_to_fix() {
        let report = examine(&CUBE, &SIDES);
        assert_eq!(
            report,
            json!({ "vertices": 8, "faces": 6, "quads": 6, "parts": 1 })
        );
        let made = cuboid([1.0, 2.0, 3.0], [4, 4, 4]).unwrap();
        let corners: Vec<u32> = made.corners.iter().map(|corner| *corner as u32).collect();
        let starts: Vec<u32> = made.starts.iter().map(|start| *start as u32).collect();
        let arrays = Arrays {
            vertices: &made.vertices,
            corners: &corners,
            starts: &starts,
            loose_edges: 0,
        };
        assert!(arrays.report().unwrap()["fix"].is_null());
    }

    #[test]
    fn holes_and_flipped_faces_are_found_with_their_place() {
        let report = examine(&CUBE, &SIDES[1..]);
        assert_eq!(report["holes"], 1);
        assert_eq!(report["open_edges"]["count"], 4);
        assert_eq!(report["open_edges"]["near"][0][2], -1.0);

        let mut sides = SIDES;
        sides[1] = &[7, 6, 5, 4];
        let report = examine(&CUBE, &sides);
        assert_eq!(report["flipped_neighbours"]["count"], 4);
        assert_eq!(report["fix"]["do"][0]["op"], "recalc_face_normals");

        let inverted: Vec<Vec<u32>> = SIDES
            .iter()
            .map(|side| side.iter().rev().copied().collect())
            .collect();
        let inverted: Vec<&[u32]> = inverted.iter().map(Vec::as_slice).collect();
        assert_eq!(examine(&CUBE, &inverted)["parts_inside_out"], 1);
    }

    #[test]
    fn doubles_overlaps_and_loose_parts_are_found() {
        let mut vertices = CUBE.to_vec();
        vertices.extend([
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ]);
        vertices.push([5.0, 0.0, 0.0]);
        let mut faces = SIDES.to_vec();
        faces.push(&[8, 9, 10, 11]);
        let report = examine(&vertices, &faces);
        assert_eq!(report["double_vertices"]["count"], 4);
        assert_eq!(report["overlapping_faces"]["count"], 1);
        assert_eq!(
            report["overlapping_faces"]["near"][0],
            json!([0.0, 0.0, 1.0])
        );
        assert_eq!(report["loose_vertices"]["near"][0], json!([5.0, 0.0, 0.0]));
        assert_eq!(report["parts"], 2);
    }

    #[test]
    fn one_moved_vertex_breaks_the_symmetry() {
        let made = cuboid([2.0, 2.0, 2.0], [4, 4, 4]).unwrap();
        let mut vertices = made.vertices.clone();
        vertices[0][2] += 0.1;
        let corners: Vec<u32> = made.corners.iter().map(|corner| *corner as u32).collect();
        let starts: Vec<u32> = made.starts.iter().map(|start| *start as u32).collect();
        let arrays = Arrays {
            vertices: &vertices,
            corners: &corners,
            starts: &starts,
            loose_edges: 0,
        };
        assert_eq!(arrays.report().unwrap()["not_mirrored_in_x"]["count"], 2);
    }

    #[test]
    fn empty_faces_and_slivers_are_told_apart() {
        let vertices = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [1.0, 0.001, 0.0],
        ];
        let report = examine(&vertices, &[&[0, 1, 2], &[0, 2, 3]]);
        assert_eq!(report["empty_faces"]["count"], 1);
        assert_eq!(report["slivers"]["count"], 1);
    }

    /// A flat sheet of unit triangles, `side` by `side` squares.
    fn sheet(side: u32) -> (Vec<Point>, Vec<Vec<u32>>) {
        let vertices = (0..=side)
            .flat_map(|y| (0..=side).map(move |x| [x as f32, y as f32, 0.0]))
            .collect();
        let at = |x: u32, y: u32| y * (side + 1) + x;
        let faces = (0..side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                [
                    vec![at(x, y), at(x + 1, y), at(x + 1, y + 1)],
                    vec![at(x, y), at(x + 1, y + 1), at(x, y + 1)],
                ]
            })
            .collect();
        (vertices, faces)
    }

    #[test]
    fn a_triangle_far_larger_than_the_rest_is_found() {
        let (mut vertices, mut faces) = sheet(10);
        let report = |vertices: &[Point], faces: &[Vec<u32>]| {
            let faces: Vec<&[u32]> = faces.iter().map(Vec::as_slice).collect();
            examine(vertices, &faces)
        };
        assert!(report(&vertices, &faces)["oversized_triangles"].is_null());

        // Two of its corners are far away, and it is a hundred times the size of the others.
        let first = vertices.len() as u32;
        vertices.extend([[20.0, 0.0, 0.0], [220.0, 0.0, 0.0], [20.0, 200.0, 0.0]]);
        faces.push(vec![first, first + 1, first + 2]);
        let found = &report(&vertices, &faces)["oversized_triangles"];
        assert_eq!(found["count"], 1);
        let near = found["near"][0].as_array().unwrap();
        assert!(near[0].as_f64().unwrap() > 50.0 && near[1].as_f64().unwrap() > 50.0);

        // Far larger quads are not asked: a flat panel between bevels is one.
        let (mut vertices, mut faces) = sheet(10);
        let first = vertices.len() as u32;
        vertices.extend([
            [20.0, 0.0, 0.0],
            [220.0, 0.0, 0.0],
            [220.0, 200.0, 0.0],
            [20.0, 200.0, 0.0],
        ]);
        faces.push(vec![first, first + 1, first + 2, first + 3]);
        assert!(report(&vertices, &faces)["oversized_triangles"].is_null());

        // A mesh of one face has no rest to compare with.
        let alone = [[0.0, 0.0, 0.0], [1000.0, 0.0, 0.0], [0.0, 1000.0, 0.0]];
        assert!(examine(&alone, &[&[0, 1, 2]])["oversized_triangles"].is_null());
    }

    #[test]
    fn damaged_arrays_are_refused() {
        let arrays = Arrays {
            vertices: &CUBE,
            corners: &[0, 1, 99],
            starts: &[0],
            loose_edges: 0,
        };
        assert!(arrays.report().is_err());
    }
}
