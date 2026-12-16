//! Melts simple bodies into one smooth skin of quads.
//!
//! Each body is a signed distance function (Inigo Quilez's collection). A smooth minimum joins
//! them, and naive surface nets (Gibson 1998) turn the result into a closed mesh of quads, which
//! subdivides and sculpts better than the triangles of marching cubes.

use crate::mesh::{Mesh, Vec3, add_scaled, dot, length, sub};
use std::thread;

#[derive(Clone)]
pub enum Body {
    Ellipsoid {
        radii: Vec3,
    },
    Box {
        half: Vec3,
        round: f64,
    },
    /// Upright, like the cylinder of a step.
    Cylinder {
        radius: f64,
        half: f64,
        round: f64,
    },
    Torus {
        radius: f64,
        tube: f64,
    },
    /// From the origin to `to`, with a radius at each end.
    Capsule {
        to: Vec3,
        radius: f64,
        end: f64,
    },
}

pub struct Part {
    pub body: Body,
    pub at: Vec3,
    /// Columns of the rotation matrix.
    pub axes: [Vec3; 3],
    /// Width of the soft transition to the parts before it.
    pub smooth: f64,
    /// Take this body away instead of adding it.
    pub cut: bool,
}

impl Body {
    /// Distance from the surface, negative inside.
    fn distance(&self, p: Vec3) -> f64 {
        match *self {
            Body::Ellipsoid { radii } => {
                // Exact for a sphere, close enough near the surface of an ellipsoid.
                let outer = length([0, 1, 2].map(|axis| p[axis] / radii[axis]));
                let inner = length([0, 1, 2].map(|axis| p[axis] / (radii[axis] * radii[axis])));
                if inner < 1e-12 {
                    -radii.into_iter().fold(f64::MAX, f64::min)
                } else {
                    outer * (outer - 1.0) / inner
                }
            }
            Body::Box { half, round } => {
                let q = [0, 1, 2].map(|axis| p[axis].abs() - half[axis] + round);
                let outside = length(q.map(|part| part.max(0.0)));
                outside + q[0].max(q[1]).max(q[2]).min(0.0) - round
            }
            Body::Cylinder {
                radius,
                half,
                round,
            } => {
                let q = [p[0].hypot(p[1]) - radius + round, p[2].abs() - half + round];
                q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - round
            }
            Body::Torus { radius, tube } => (p[0].hypot(p[1]) - radius).hypot(p[2]) - tube,
            Body::Capsule { to, radius, end } => {
                let share = (dot(p, to) / dot(to, to)).clamp(0.0, 1.0);
                length(add_scaled(p, to, -share)) - (radius + (end - radius) * share)
            }
        }
    }

    /// Half the size of a box around it, and the middle of that box.
    fn extent(&self) -> (Vec3, Vec3) {
        match *self {
            Body::Ellipsoid { radii } => ([0.0; 3], radii),
            Body::Box { half, .. } => ([0.0; 3], half),
            Body::Cylinder { radius, half, .. } => ([0.0; 3], [radius, radius, half]),
            Body::Torus { radius, tube } => ([0.0; 3], [radius + tube, radius + tube, tube]),
            Body::Capsule { to, radius, end } => {
                let middle = to.map(|part| part / 2.0);
                (middle, middle.map(|part| part.abs() + radius.max(end)))
            }
        }
    }
}

impl Part {
    fn local(&self, p: Vec3) -> Vec3 {
        let p = sub(p, self.at);
        self.axes.map(|axis| dot(axis, p))
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let (middle, half) = self.body.extent();
        let turn =
            |p: Vec3| [0, 1, 2].map(|row| (0..3).map(|c| self.axes[c][row] * p[c]).sum::<f64>());
        let middle = add_scaled(turn(middle), self.at, 1.0);
        let reach = [0, 1, 2].map(|row| {
            (0..3)
                .map(|c| (self.axes[c][row] * half[c]).abs())
                .sum::<f64>()
        });
        (sub(middle, reach), add_scaled(middle, reach, 1.0))
    }
}

/// The smaller of two distances, with a fillet of width `k` where they meet.
fn smooth_min(a: f64, b: f64, k: f64) -> f64 {
    if k <= 0.0 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k / 4.0
}

/// Share of a cell that a vertex keeps away from the sides of its cell. Without it, vertices of
/// neighbouring cells meet where the surface passes a corner, and their faces become empty.
const MARGIN: f64 = 0.02;

struct Scene<'a> {
    parts: &'a [Part],
    mirror: bool,
}

impl Scene<'_> {
    fn distance(&self, mut p: Vec3) -> f64 {
        if self.mirror {
            p[0] = p[0].abs();
        }
        let mut total = f64::MAX;
        for part in self.parts {
            let own = part.body.distance(part.local(p));
            total = match (total == f64::MAX, part.cut) {
                (true, _) => own,
                (_, false) => smooth_min(total, own, part.smooth),
                (_, true) => -smooth_min(-total, own, part.smooth),
            };
        }
        total
    }

    fn slope(&self, p: Vec3, step: f64) -> Vec3 {
        [0, 1, 2].map(|axis| {
            let mut offset = [0.0; 3];
            offset[axis] = step;
            (self.distance(add_scaled(p, offset, 1.0)) - self.distance(add_scaled(p, offset, -1.0)))
                / (2.0 * step)
        })
    }
}

/// `detail` is the number of cells along the longest side.
pub fn blend(parts: &[Part], mirror: bool, detail: usize) -> Result<Mesh, String> {
    if parts.first().is_none_or(|part| part.cut) {
        return Err("parts must begin with a body that is not cut away".into());
    }
    let scene = Scene { parts, mirror };
    let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
    for part in parts.iter().filter(|part| !part.cut) {
        let (from, to) = part.bounds();
        for axis in 0..3 {
            // A fillet can swell outward by a quarter of its width.
            low[axis] = low[axis].min(from[axis] - part.smooth / 4.0);
            high[axis] = high[axis].max(to[axis] + part.smooth / 4.0);
        }
    }
    if mirror {
        high[0] = high[0].max(-low[0]);
        low[0] = -high[0];
    }
    let size = sub(high, low);
    let cell = size.into_iter().fold(0.0, f64::max) / detail as f64;
    if cell <= 0.0 || !cell.is_finite() {
        return Err("the parts have no size".into());
    }
    // Two cells of air on each side. An even count keeps x = 0 on a line of the grid.
    let counts = size.map(|side| ((side / cell / 2.0).ceil() as usize + 2) * 2);
    // Flat sides often lie on round numbers. Off the lines of the grid they cut cells cleanly.
    let shift = [if mirror { 0.0 } else { 0.31 }, 0.31, 0.31].map(|share| share * cell);
    let center = [0, 1, 2].map(|axis| (low[axis] + high[axis]) / 2.0 + shift[axis]);
    let [nx, ny, nz] = counts.map(|count| count + 1);
    // From the middle outward, so that both halves of a mirrored body are equal to the last bit.
    let place = |x: usize, y: usize, z: usize| {
        let steps =
            [(x, 0), (y, 1), (z, 2)].map(|(index, axis)| index as f64 - counts[axis] as f64 / 2.0);
        [0, 1, 2].map(|axis| center[axis] + steps[axis] * cell)
    };

    let mut field = vec![0.0f32; nx * ny * nz];
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let layers = nz.div_ceil(threads);
    thread::scope(|scope| {
        for (number, block) in field.chunks_mut(nx * ny * layers).enumerate() {
            let scene = &scene;
            scope.spawn(move || {
                for (index, value) in block.iter_mut().enumerate() {
                    let index = index + number * nx * ny * layers;
                    let p = place(index % nx, index / nx % ny, index / (nx * ny));
                    *value = scene.distance(p) as f32;
                }
            });
        }
    });

    // One vertex in each cell that the surface passes, in the middle of where it crosses edges.
    let at = |x: usize, y: usize, z: usize| x + nx * (y + ny * z);
    let corners: [[usize; 3]; 8] = std::array::from_fn(|i| [i & 1, i >> 1 & 1, i >> 2]);
    let mut mesh = Mesh {
        smooth: Some(180.0),
        ..Mesh::default()
    };
    let mut vertex_of = vec![-1i32; field.len()];
    // With the lower corner of its cell, which it may not leave.
    let mut points: Vec<(Vec3, Vec3)> = Vec::new();
    for z in 0..nz - 1 {
        for y in 0..ny - 1 {
            for x in 0..nx - 1 {
                let values = corners.map(|[i, j, k]| f64::from(field[at(x + i, y + j, z + k)]));
                let inside = values.iter().filter(|value| **value < 0.0).count();
                if inside == 0 || inside == 8 {
                    continue;
                }
                let (mut sum, mut crossings) = ([0.0; 3], 0.0);
                for a in 0..8 {
                    for bit in [1, 2, 4] {
                        let b = a | bit;
                        if b != a && (values[a] < 0.0) != (values[b] < 0.0) {
                            let share = values[a] / (values[a] - values[b]);
                            for axis in 0..3 {
                                let (from, to) = (corners[a][axis] as f64, corners[b][axis] as f64);
                                sum[axis] += from + (to - from) * share;
                            }
                            crossings += 1.0;
                        }
                    }
                }
                vertex_of[at(x, y, z)] = points.len() as i32;
                let corner = place(x, y, z);
                points.push((add_scaled(corner, sum, cell / crossings), corner));
            }
        }
    }
    if points.is_empty() {
        return Err("nothing is left of the parts; the last ones cut everything away".into());
    }
    crate::mesh::check_count(points.len())?;

    // A step along the slope puts the vertices onto the true surface.
    let share = points.len().div_ceil(threads);
    thread::scope(|scope| {
        for block in points.chunks_mut(share) {
            let scene = &scene;
            scope.spawn(move || {
                for (point, corner) in block {
                    for _ in 0..2 {
                        let slope = scene.slope(*point, cell * 0.1);
                        let steep = dot(slope, slope);
                        if steep > 1e-6 {
                            *point = add_scaled(*point, slope, -scene.distance(*point) / steep);
                            for axis in 0..3 {
                                let margin = cell * MARGIN;
                                let (from, to) =
                                    (corner[axis] + margin, corner[axis] + cell - margin);
                                point[axis] = point[axis].clamp(from, to);
                            }
                        }
                    }
                }
            });
        }
    });
    mesh.vertices = points
        .iter()
        .map(|(point, _)| point.map(|part| part as f32))
        .collect();

    // One quad across each edge of the grid that the surface crosses.
    for z in 1..nz - 1 {
        for y in 1..ny - 1 {
            for x in 1..nx - 1 {
                let here = field[at(x, y, z)] < 0.0;
                for (axis, next) in [at(x + 1, y, z), at(x, y + 1, z), at(x, y, z + 1)]
                    .into_iter()
                    .enumerate()
                {
                    if here == (field[next] < 0.0) {
                        continue;
                    }
                    let around = match axis {
                        0 => [
                            at(x, y - 1, z - 1),
                            at(x, y, z - 1),
                            at(x, y, z),
                            at(x, y - 1, z),
                        ],
                        1 => [
                            at(x - 1, y, z - 1),
                            at(x - 1, y, z),
                            at(x, y, z),
                            at(x, y, z - 1),
                        ],
                        _ => [
                            at(x - 1, y - 1, z),
                            at(x, y - 1, z),
                            at(x, y, z),
                            at(x - 1, y, z),
                        ],
                    };
                    let mut quad = around.map(|cell| vertex_of[cell]);
                    if !here {
                        quad.reverse();
                    }
                    mesh.face(&quad, &[]);
                }
            }
        }
    }
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPRIGHT: [Vec3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    fn part(body: Body, at: Vec3, smooth: f64) -> Part {
        Part {
            body,
            at,
            axes: UPRIGHT,
            smooth,
            cut: false,
        }
    }

    fn ball(radius: f64, at: Vec3, smooth: f64) -> Part {
        part(Body::Ellipsoid { radii: [radius; 3] }, at, smooth)
    }

    /// Volume by the divergence theorem; it also proves that the faces look outward.
    fn volume(mesh: &Mesh) -> f64 {
        mesh.corners
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .map(|triangle| triangle.map(|i| mesh.vertices[i as usize].map(f64::from)))
            .map(|[a, b, c]| dot(a, crate::mesh::cross(b, c)) / 6.0)
            .sum()
    }

    fn is_closed(mesh: &Mesh) -> bool {
        let mut edges = std::collections::HashMap::new();
        for quad in mesh.corners.as_chunks::<4>().0 {
            for side in 0..4 {
                *edges.entry((quad[side], quad[(side + 1) % 4])).or_insert(0) += 1;
            }
        }
        edges
            .iter()
            .all(|((a, b), count)| edges.get(&(*b, *a)) == Some(count))
    }

    #[test]
    fn a_ball_is_round_closed_and_made_of_quads() {
        let mesh = blend(&[ball(1.0, [0.3, 0.0, 0.0], 0.0)], false, 32).unwrap();
        assert!(is_closed(&mesh));
        assert!((volume(&mesh) - 4.18879).abs() < 0.03, "{}", volume(&mesh));
        for vertex in &mesh.vertices {
            let distance = length(sub(vertex.map(f64::from), [0.3, 0.0, 0.0]));
            // At most the margin off, along all three axes.
            let allowed = MARGIN * 2.0 / 32.0 * 3f64.sqrt();
            assert!((distance - 1.0).abs() < allowed, "{distance}");
        }
    }

    #[test]
    fn smooth_parts_grow_together() {
        let apart = [
            ball(0.5, [-0.45, 0.0, 0.0], 0.0),
            ball(0.5, [0.45, 0.0, 0.0], 0.0),
        ];
        let melted = [
            ball(0.5, [-0.45, 0.0, 0.0], 0.4),
            ball(0.5, [0.45, 0.0, 0.0], 0.4),
        ];
        let (apart, melted) = (
            blend(&apart, false, 48).unwrap(),
            blend(&melted, false, 48).unwrap(),
        );
        assert!(is_closed(&apart) && is_closed(&melted));
        assert!(volume(&melted) > volume(&apart) + 0.01);
    }

    #[test]
    fn every_body_has_its_volume() {
        for (body, wanted) in [
            (
                Body::Box {
                    half: [0.5, 0.4, 0.3],
                    round: 0.0,
                },
                0.48,
            ),
            (
                Body::Cylinder {
                    radius: 0.5,
                    half: 0.5,
                    round: 0.0,
                },
                std::f64::consts::FRAC_PI_4,
            ),
            (
                Body::Torus {
                    radius: 0.5,
                    tube: 0.2,
                },
                0.39478,
            ),
            (
                Body::Capsule {
                    to: [0.0, 0.0, 1.0],
                    radius: 0.3,
                    end: 0.3,
                },
                0.39584,
            ),
        ] {
            let mesh = blend(&[part(body, [0.0; 3], 0.0)], false, 64).unwrap();
            let found = volume(&mesh);
            assert!(
                is_closed(&mesh) && (found / wanted - 1.0).abs() < 0.03,
                "{found} {wanted}"
            );
        }
    }

    #[test]
    fn a_mirror_makes_both_halves_equal() {
        let parts = [
            ball(0.5, [0.0, 0.0, 0.0], 0.1),
            part(
                Body::Capsule {
                    to: [0.8, 0.0, 0.3],
                    radius: 0.2,
                    end: 0.1,
                },
                [0.2, 0.0, 0.0],
                0.1,
            ),
        ];
        let mesh = blend(&parts, true, 40).unwrap();
        let near = |p: [f32; 3]| {
            mesh.vertices
                .iter()
                .any(|q| (0..3).all(|axis| (p[axis] - q[axis]).abs() < 1e-4))
        };
        assert!(mesh.vertices.iter().all(|p| near([-p[0], p[1], p[2]])));
    }

    #[test]
    fn cutting_takes_away() {
        let mut hole = part(
            Body::Cylinder {
                radius: 0.2,
                half: 2.0,
                round: 0.0,
            },
            [0.0; 3],
            0.0,
        );
        hole.cut = true;
        let block = part(
            Body::Box {
                half: [0.5; 3],
                round: 0.0,
            },
            [0.0; 3],
            0.0,
        );
        let mesh = blend(&[block, hole], false, 48).unwrap();
        assert!((volume(&mesh) - (1.0 - 0.12566)).abs() < 0.03);
        let mut all = ball(3.0, [0.0; 3], 0.0);
        all.cut = true;
        assert!(blend(&[ball(1.0, [0.0; 3], 0.0), all], false, 16).is_err());
    }
}
