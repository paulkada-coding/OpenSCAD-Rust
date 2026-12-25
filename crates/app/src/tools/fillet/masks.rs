//! The shapes that are cut or added, drawn before the code changes. The same
//! shapes as those of the modules in [`super::code`].

use std::f64::consts::{FRAC_PI_2, PI};

use geometry::Mesh;
use geometry::glam::{DMat4, DVec2, DVec3};

use super::Shape;
use super::code::far_on_faces;
use super::plan::{Corner, Piece, Plan, spread, turn_between};

/// Sides drawn for half a turn of a fillet.
const SIDES: f64 = 32.0;

/// The shapes of a plan in all the copies of the objects; `size` is in the
/// model.
pub fn preview(plan: &Plan, shape: Shape, size: f64) -> Mesh {
    let mut all = Mesh::new();
    for part in &plan.parts {
        let size = size / part.scale;
        let margin = plan.preview_margin() / part.scale;
        let mut own = Mesh::new();
        for piece in &part.pieces {
            add_piece(&mut own, piece, shape, size, margin);
        }
        if shape == Shape::Fillet {
            for corner in &part.corners {
                add_corner(&mut own, corner, size);
            }
        }
        for placement in &part.placements {
            append(&mut all, &own, placement);
        }
    }
    all
}

fn append(all: &mut Mesh, part: &Mesh, placement: &DMat4) {
    let first = all.vertices.len() as u32;
    let vertices = part.vertices.iter();
    all.vertices
        .extend(vertices.map(|v| placement.transform_point3(*v)));
    // A mirrored triangle would be seen from behind.
    let mirrored = placement.determinant() < 0.0;
    all.triangles.extend(part.triangles.iter().map(|t| {
        let [a, b, c] = t.map(|v| v + first);
        if mirrored { [a, c, b] } else { [a, b, c] }
    }));
}

/// The section across an edge at the origin, counterclockwise: X is where the
/// first face looks, and the second looks `turn` radians further. The first
/// point sees all the others.
fn section(shape: Shape, turn: f64, size: f64, margin: f64) -> Vec<DVec2> {
    let steps = match shape {
        Shape::Fillet => (turn / PI * SIDES).ceil().max(1.0),
        Shape::Chamfer => 1.0,
    };
    let far = size * spread(shape, turn);
    let reach = far + margin / (turn / steps / 2.0).tan();
    let across = DVec2::from_angle(turn);
    let mut points = vec![
        DVec2::new(margin, margin * (turn / 2.0).tan()),
        across * margin + across.perp() * reach,
    ];
    for i in (1..steps as u32).rev() {
        let at = DVec2::from_angle(f64::from(i) * turn / steps);
        points.push(at * size - DVec2::new(size, far));
    }
    points.push(DVec2::new(margin, -reach));
    points
}

fn add_piece(mesh: &mut Mesh, piece: &Piece, shape: Shape, size: f64, margin: f64) {
    match piece {
        Piece::Line { ends, toward, over } => {
            let z = (ends[1] - ends[0]).normalize_or_zero();
            let x = toward[0];
            let y = z.cross(x);
            let outline = section(shape, turn_between(z, *toward), size, margin);
            let far = far_on_faces(shape, size, *ends, *toward);
            let ring = |origin: DVec3| -> Vec<DVec3> {
                outline.iter().map(|p| origin + x * p.x + y * p.y).collect()
            };
            let rings = [
                ring(ends[0] - z * over[0].length(far)),
                ring(ends[1] + z * over[1].length(far)),
            ];
            sweep(mesh, &rings, false, false);
        }
        Piece::Rim {
            center,
            start,
            up,
            hole,
            sides,
            angle,
        } => {
            let outline = section(shape, FRAC_PI_2, size, margin);
            let radius = start.distance(*center);
            let x = (*start - *center).normalize_or_zero();
            let y = up.cross(x);
            let side = if *hole { -1.0 } else { 1.0 };
            let closed = *angle == 360.0;
            let steps = (f64::from(*sides) * angle / 360.0 - 1e-6).ceil().max(1.0) as u32;
            let count = if closed { steps } else { steps + 1 };
            let rings: Vec<Vec<DVec3>> = (0..count)
                .map(|i| {
                    let turned = (angle * f64::from(i) / f64::from(steps)).to_radians();
                    let outward = x * turned.cos() + y * turned.sin();
                    outline
                        .iter()
                        .map(|p| {
                            let distance = (radius + side * p.y).max(0.0);
                            *center + outward * distance + *up * p.x
                        })
                        .collect()
                })
                .collect();
            sweep(mesh, &rings, closed, *hole);
        }
    }
}

/// The surface through outlines with the same number of points, seen
/// counterclockwise from the side they go to (clockwise if `flipped`).
fn sweep(mesh: &mut Mesh, rings: &[Vec<DVec3>], closed: bool, flipped: bool) {
    let Some(points) = rings.first().map(|r| r.len() as u32) else {
        return;
    };
    let first = mesh.vertices.len() as u32;
    let count = rings.len() as u32;
    mesh.vertices.extend(rings.iter().flatten());
    let mut add = |[a, b, c]: [u32; 3]| {
        let triangle = if flipped { [a, c, b] } else { [a, b, c] };
        mesh.triangles.push(triangle.map(|v| v + first));
    };
    for ring in 0..if closed { count } else { count - 1 } {
        let (here, next) = (ring * points, (ring + 1) % count * points);
        for i in 0..points {
            let j = (i + 1) % points;
            add([here + i, here + j, next + j]);
            add([here + i, next + j, next + i]);
        }
    }
    if !closed {
        let last = (count - 1) * points;
        for i in 1..points - 1 {
            add([0, i + 1, i]);
            add([last, last + i, last + i + 1]);
        }
    }
}

/// The round surface of a corner.
fn add_corner(mesh: &mut Mesh, corner: &Corner, size: f64) {
    let steps = (SIDES / 2.0) as u32;
    let [a, b, c] = corner.toward;
    let center = corner.point - (a + b + c) * size;
    let first = mesh.vertices.len() as u32;
    let quarter = |i: u32| (FRAC_PI_2 * f64::from(i) / f64::from(steps)).sin_cos();
    for i in 0..=steps {
        let (up, out) = quarter(i);
        for j in 0..=steps {
            let (s, t) = quarter(j);
            mesh.vertices
                .push(center + ((a * t + b * s) * out + c * up) * size);
        }
    }
    // Facing away from the center.
    let flipped = a.cross(b).dot(c) < 0.0;
    let row = steps + 1;
    for i in 0..steps {
        for j in 0..steps {
            let at = first + i * row + j;
            for [p, q, r] in [[at, at + 1, at + row + 1], [at, at + row + 1, at + row]] {
                mesh.triangles
                    .push(if flipped { [p, r, q] } else { [p, q, r] });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_have_the_right_area() {
        for turn in [40.0_f64, 90.0, 135.0].map(f64::to_radians) {
            for shape in [Shape::Fillet, Shape::Chamfer] {
                let points = section(shape, turn, 2.0, 1e-9);
                let area: f64 = (0..points.len())
                    .map(|i| points[i].perp_dot(points[(i + 1) % points.len()]) / 2.0)
                    .sum();
                let steps = (turn / PI * SIDES).ceil();
                let expected = match shape {
                    Shape::Fillet => {
                        4.0 * ((turn / 2.0).tan() - steps / 2.0 * (turn / steps).sin())
                    }
                    Shape::Chamfer => 2.0 * turn.sin(),
                };
                assert!((area - expected).abs() < 1e-6, "{turn}: {area} {expected}");
            }
        }
    }
}
