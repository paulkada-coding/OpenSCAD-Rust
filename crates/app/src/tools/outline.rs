//! The outline of a flat face, and the code of a new piece made from it: a
//! `linear_extrude` placed on the face.

use std::collections::{BTreeMap, BTreeSet};

use geometry::glam::{DVec2, DVec3};
use geometry::{Mesh, cos_degrees, sin_degrees};
use scad_syntax::edit::{Transform, format_number};

use super::math;

/// How far a new piece goes into the object (or, for a cut, out of it), so
/// that no seam is left between them.
pub const OVERLAP: f64 = 0.01;
/// Points this near to each other, or to a line, are the same (millimeters):
/// the numbers in the code have six decimals.
const SAME: f64 = 1e-6;
/// How far from a circle its points can be. Larger than [`SAME`], since the
/// circle is found from the points.
const ROUND: f64 = 1e-5;
/// Fewest sides of an outline written as a circle.
const FEWEST_SIDES: usize = 8;
/// Directions closer than this to an axis are along it.
const ALONG: f64 = 1e-7;

/// The border of some triangles of a mesh as closed lines, counterclockwise
/// around the material seen from outside (so clockwise around holes). `None`
/// when a line is not closed.
pub fn border(mesh: &Mesh, triangles: &[u32]) -> Option<Vec<Vec<DVec3>>> {
    // Two neighbors go along their common side in opposite directions.
    let mut sides = BTreeSet::new();
    for &t in triangles {
        let [a, b, c] = mesh.triangles[t as usize];
        for (from, to) in [(a, b), (b, c), (c, a)] {
            if from != to && !sides.remove(&(to, from)) {
                sides.insert((from, to));
            }
        }
    }
    let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (from, to) in sides {
        next.entry(from).or_default().push(to);
    }
    let mut lines = Vec::new();
    while let Some(start) = next.keys().next().copied() {
        let mut line = vec![mesh.vertices[start as usize]];
        let mut at = start;
        loop {
            let ways = next.get_mut(&at)?;
            let to = ways.pop()?;
            if ways.is_empty() {
                next.remove(&at);
            }
            if to == start {
                break;
            }
            line.push(mesh.vertices[to as usize]);
            at = to;
        }
        lines.push(line);
    }
    (!lines.is_empty()).then_some(lines)
}

/// The code of a piece between a flat face, given by its [`border`], and where
/// it is after moving by `distance` along its normal: material to add when
/// positive, to cut away when negative.
pub fn piece(lines: &[Vec<DVec3>], normal: DVec3, distance: f64) -> Option<String> {
    let points: Vec<DVec3> = lines.iter().flatten().copied().collect();
    let plane = Plane::new(normal, &points);
    let flat: Vec<Vec<DVec2>> = lines
        .iter()
        .map(|line| without_useless_points(line.iter().map(|p| plane.flat(*p)).collect()))
        .filter(|line| line.len() >= 3)
        .collect();
    let (corner, shape) = profile(&flat)?;

    // From one end to the other, along the normal.
    let (from, to) = if distance > 0.0 {
        (-OVERLAP, distance)
    } else {
        (distance, OVERLAP)
    };
    Some(plane.extrusion(corner, &shape, from, to))
}

/// The plane of a face, with the axes of the code written on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// The angles of the `rotate()` in the code.
    turn: [f64; 3],
    /// The axes of the 2D shapes, and the direction they are extruded in.
    pub u: DVec3,
    pub v: DVec3,
    w: DVec3,
    /// Position along `w`.
    level: f64,
    /// Whether `w` goes out of the face, and not into it.
    pub outward: bool,
}

impl Plane {
    /// The plane with this normal through some points (one at least).
    pub fn new(normal: DVec3, points: &[DVec3]) -> Self {
        let turn = turn_towards(normal);
        let m = math::matrix_of(&Transform::Rotate(turn));
        let [u, v, w] = [m.x_axis, m.y_axis, m.z_axis].map(|axis| axis.truncate());
        Self {
            turn,
            u,
            v,
            w,
            level: points.iter().map(|p| p.dot(w)).sum::<f64>() / points.len() as f64,
            outward: normal.dot(w) > 0.0,
        }
    }

    pub fn normal(&self) -> DVec3 {
        if self.outward { self.w } else { -self.w }
    }

    /// Whether its axes are those of the model.
    pub fn is_aligned(&self) -> bool {
        self.w.to_array().iter().any(|x| x.abs() > 1.0 - 1e-9)
    }

    /// Whether two planes are the same, apart from rounding.
    pub fn is_same(&self, other: &Self) -> bool {
        self.turn == other.turn
            && self.outward == other.outward
            && (self.level - other.level).abs() < SAME
    }

    pub fn flat(&self, p: DVec3) -> DVec2 {
        DVec2::new(p.dot(self.u), p.dot(self.v))
    }

    pub fn point(&self, p: DVec2) -> DVec3 {
        self.u * p.x + self.v * p.y + self.w * self.level
    }

    /// The code of a 2D shape with its origin at a point of the plane, extruded
    /// between two distances from it along the normal.
    pub fn extrusion(&self, at: DVec2, shape: &str, from: f64, to: f64) -> String {
        let low = if self.outward {
            self.level + from
        } else {
            self.level - to
        };
        let position = self.u * at.x + self.v * at.y + self.w * low;
        let mut code = placed(&position.to_array());
        if self.turn != [0.0; 3] {
            code.push_str(&format!("rotate({}) ", numbers(&self.turn)));
        }
        code.push_str(&format!(
            "linear_extrude({}) {shape}",
            format_number(to - from)
        ));
        code
    }
}

/// The angles of a `rotate()` that turns Z along a direction or, when that
/// direction is one of the axes, against it: whichever is easier to read.
fn turn_towards(normal: DVec3) -> [f64; 3] {
    let DVec3 { x, y, z } = normal;
    let turn = if x.hypot(y) < ALONG {
        [0.0; 3]
    } else if y.hypot(z) < ALONG {
        // The plane's own axes are Y and Z.
        [90.0, 0.0, 90.0]
    } else if x.hypot(z) < ALONG {
        [90.0, 0.0, 0.0]
    } else if x.abs() < ALONG {
        [(-y).atan2(z).to_degrees(), 0.0, 0.0]
    } else {
        [
            0.0,
            x.hypot(y).atan2(z).to_degrees(),
            y.atan2(x).to_degrees(),
        ]
    };
    // As they are written, so that the points are projected on the plane that
    // the code will make.
    turn.map(|angle| (angle * 1e6).round() / 1e6 + 0.0)
}

/// Drops the points along straight lines, and begins at the lowest corner.
pub fn without_useless_points(mut points: Vec<DVec2>) -> Vec<DVec2> {
    points.dedup_by(|a, b| a.distance(*b) < SAME);
    while points.len() > 1 && points[0].distance(points[points.len() - 1]) < SAME {
        points.pop();
    }
    let count = points.len();
    let mut kept: Vec<DVec2> = (0..count)
        .filter(|&i| {
            let (before, after) = (points[(i + count - 1) % count], points[(i + 1) % count]);
            let direction = (after - before).normalize_or_zero();
            // Also zero where the line turns back on itself.
            direction.perp_dot(points[i] - before).abs() > SAME
        })
        .map(|i| points[i])
        .collect();
    // Adding zero turns `-0` into `0`.
    let rounded = |x: f64| (x / SAME).round() + 0.0;
    let lowest = (0..kept.len()).min_by(|&a, &b| {
        let key = |i: usize| (rounded(kept[i].y), rounded(kept[i].x));
        let ((ay, ax), (by, bx)) = (key(a), key(b));
        ay.total_cmp(&by).then(ax.total_cmp(&bx))
    });
    if let Some(lowest) = lowest {
        kept.rotate_left(lowest);
    }
    kept
}

/// Twice the area inside a closed line, negative when it goes clockwise.
pub fn double_area(line: &[DVec2]) -> f64 {
    let next = line.iter().cycle().skip(1);
    line.iter().zip(next).map(|(a, b)| a.perp_dot(*b)).sum()
}

pub fn bounds(line: &[DVec2]) -> (DVec2, DVec2) {
    line.iter()
        .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(low, high), &p| {
            (low.min(p), high.max(p))
        })
}

/// The 2D code of an outline, with the point to put its origin at.
pub fn profile(lines: &[Vec<DVec2>]) -> Option<(DVec2, String)> {
    let size = |i: usize| double_area(&lines[i]).abs();
    let outer = (0..lines.len()).max_by(|&a, &b| size(a).total_cmp(&size(b)))?;
    let simple: Option<Vec<(DVec2, String)>> = lines
        .iter()
        .map(|line| rectangle(line).or_else(|| circle(line)))
        .collect();
    if let Some(mut shapes) = simple {
        let (origin, base) = shapes.remove(outer);
        if shapes.is_empty() {
            return Some((origin, base));
        }
        let mut code = format!("difference() {{\n    {base}\n");
        for (at, hole) in shapes {
            let at = at - origin;
            let call = placed(&at.to_array());
            code.push_str(&format!("    {call}{hole}\n"));
        }
        code.push('}');
        return Some((origin, code));
    }

    let (origin, _) = bounds(&lines[outer]);
    let points: Vec<String> = lines
        .iter()
        .flatten()
        .map(|p| numbers(&(*p - origin).to_array()))
        .collect();
    let points = list(&points, 6);
    if lines.len() == 1 {
        return Some((origin, format!("polygon({points});")));
    }
    let mut paths = Vec::new();
    let mut first = 0;
    for line in lines {
        let path: Vec<String> = (first..first + line.len()).map(|i| i.to_string()).collect();
        paths.push(list(&path, 20));
        first += line.len();
    }
    // The outer line first, as OpenSCAD's manual has it.
    paths.swap(0, outer);
    let paths = paths.join(", ");
    Some((
        origin,
        format!("polygon(points = {points}, paths = [{paths}]);"),
    ))
}

fn rectangle(line: &[DVec2]) -> Option<(DVec2, String)> {
    let (low, high) = bounds(line);
    let is_corner = |p: &DVec2| {
        let on = |x: f64, low: f64, high: f64| (x - low).abs() < SAME || (x - high).abs() < SAME;
        on(p.x, low.x, high.x) && on(p.y, low.y, high.y)
    };
    (line.len() == 4 && line.iter().all(is_corner)).then(|| {
        let size = numbers(&(high - low).to_array());
        (low, format!("square({size});"))
    })
}

/// A circle as `circle()` makes it, with a point on its X axis.
fn circle(line: &[DVec2]) -> Option<(DVec2, String)> {
    let count = line.len();
    if count < FEWEST_SIDES {
        return None;
    }
    let center = line.iter().sum::<DVec2>() / count as f64;
    let radius = line[0].distance(center);
    let step = 360.0 / count as f64;
    let is_on = |p: &DVec2| {
        let from_center = *p - center;
        let angle = from_center.y.atan2(from_center.x).to_degrees();
        let angle = (angle / step).round() * step;
        let ideal = DVec2::new(cos_degrees(angle), sin_degrees(angle)) * radius;
        ideal.distance(from_center) < ROUND
    };
    line.iter().all(is_on).then(|| {
        let radius = format_number(radius);
        (center, format!("circle(r = {radius}, $fn = {count});"))
    })
}

/// `[1, 2.5]`.
pub fn numbers(values: &[f64]) -> String {
    let items: Vec<String> = values.iter().map(|v| format_number(*v)).collect();
    format!("[{}]", items.join(", "))
}

/// A `translate()`, unless it would do nothing.
fn placed(position: &[f64]) -> String {
    if position.iter().all(|x| format_number(*x) == "0") {
        String::new()
    } else {
        format!("translate({}) ", numbers(position))
    }
}

/// A list, on several lines when it is long.
fn list(items: &[String], per_line: usize) -> String {
    if items.len() <= per_line {
        return format!("[{}]", items.join(", "));
    }
    let lines: Vec<String> = items.chunks(per_line).map(|c| c.join(", ")).collect();
    format!("[\n    {}\n]", lines.join(",\n    "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_planes_are_on_the_face() {
        let directions = [
            DVec3::X,
            -DVec3::X,
            DVec3::Y,
            -DVec3::Y,
            DVec3::Z,
            -DVec3::Z,
            DVec3::new(0.0, 1.0, 1.0),
            DVec3::new(0.0, -2.0, -1.0),
            DVec3::new(1.0, 0.0, 1.0),
            DVec3::new(-1.0, 2.0, -3.0),
        ];
        for direction in directions {
            let normal = direction.normalize();
            let m = math::matrix_of(&Transform::Rotate(turn_towards(normal)));
            let along = m.z_axis.truncate().dot(normal);
            assert!((along.abs() - 1.0).abs() < 1e-12, "{direction}");
        }
        assert_eq!(turn_towards(-DVec3::Z), [0.0; 3]);
        assert_eq!(turn_towards(DVec3::new(0.0, -0.5, 0.5)), [45.0, 0.0, 0.0]);
    }

    #[test]
    fn outlines_are_simplified() {
        let points = [(5, 0), (10, 0), (10, 5), (0, 5), (0, 0), (0, 0)];
        let points = points.map(|(x, y)| DVec2::new(f64::from(x), f64::from(y)));
        let kept = without_useless_points(points.to_vec());
        let expected = [(0, 0), (10, 0), (10, 5), (0, 5)];
        assert_eq!(
            kept,
            expected.map(|(x, y)| DVec2::new(f64::from(x), f64::from(y)))
        );
        assert_eq!(double_area(&kept), 100.0);
        assert_eq!(
            profile(&[kept]),
            Some((DVec2::ZERO, "square([10, 5]);".into()))
        );
    }

    #[test]
    fn long_lists_go_on_several_lines() {
        let items: Vec<String> = (0..5).map(|i| i.to_string()).collect();
        assert_eq!(list(&items, 5), "[0, 1, 2, 3, 4]");
        assert_eq!(list(&items, 3), "[\n    0, 1, 2,\n    3, 4\n]");
    }
}
