//! What is being drawn, in the coordinates of its plane: points clicked one
//! after the other, and the closed shape they make.

use geometry::Mesh;
use geometry::glam::{DVec2, DVec3};
use geometry::{cos_degrees, sin_degrees};
use scad_syntax::edit::format_number;

use super::sheet::{Snap, Snapped};
use crate::tools::gizmo::snap;
use crate::tools::outline::{self, Plane};

/// Shapes cannot be smaller than this (millimeters).
pub const SMALLEST: f64 = 1e-3;
/// Points this near to each other are the same.
const SAME: f64 = 1e-6;
/// Sides of a circle in the preview.
const SIDES: usize = 64;
const CROSSES: &str = "The sides of the polygon cross each other.";
const NO_AREA: &str = "There is nothing inside the polygon.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Rectangle,
    Circle,
    Polygon,
}

/// A closed shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Outline {
    /// Two opposite corners, as they were drawn.
    Rectangle([DVec2; 2]),
    Circle {
        center: DVec2,
        diameter: f64,
    },
    Polygon(Vec<DVec2>),
}

impl Outline {
    /// Its points, counterclockwise.
    pub fn points(&self) -> Vec<DVec2> {
        match self {
            Self::Rectangle([a, b]) => {
                let (low, high) = (a.min(*b), a.max(*b));
                vec![
                    low,
                    DVec2::new(high.x, low.y),
                    high,
                    DVec2::new(low.x, high.y),
                ]
            }
            Self::Circle { center, diameter } => (0..SIDES)
                .map(|i| {
                    let angle = 360.0 * i as f64 / SIDES as f64;
                    *center + DVec2::new(cos_degrees(angle), sin_degrees(angle)) * *diameter / 2.0
                })
                .collect(),
            Self::Polygon(points) => {
                let mut points = points.clone();
                if outline::double_area(&points) < 0.0 {
                    points.reverse();
                }
                outline::without_useless_points(points)
            }
        }
    }

    /// Where its arrow is.
    pub fn center(&self) -> DVec2 {
        match self {
            Self::Circle { center, .. } => *center,
            _ => {
                let (low, high) = outline::bounds(&self.points());
                (low + high) / 2.0
            }
        }
    }

    /// Why it cannot be extruded.
    pub fn problem(&self) -> Option<&'static str> {
        match self {
            Self::Rectangle([a, b]) => ((*b - *a).abs().min_element() < SMALLEST)
                .then_some("The sides of the rectangle must be longer than zero."),
            Self::Circle { diameter, .. } => {
                (*diameter < SMALLEST).then_some("The diameter must be larger than zero.")
            }
            Self::Polygon(_) => {
                let points = self.points();
                if points.len() < 3 {
                    Some(NO_AREA)
                } else if crosses(&points) {
                    Some(CROSSES)
                } else {
                    (outline::double_area(&points) < SMALLEST * SMALLEST).then_some(NO_AREA)
                }
            }
        }
    }

    /// Its code, with the point to put the origin of that code at. `round` is
    /// the last argument of round shapes.
    pub fn code(&self, round: &str) -> Option<(DVec2, String)> {
        match self {
            Self::Rectangle([a, b]) => {
                let size = outline::numbers(&(*b - *a).abs().to_array());
                Some((a.min(*b), format!("square({size});")))
            }
            Self::Circle { center, diameter } => {
                let diameter = format_number(*diameter);
                Some((*center, format!("circle(d = {diameter}{round});")))
            }
            Self::Polygon(_) => outline::profile(&[self.points()]),
        }
    }

    /// The solid between two distances from the plane, along its normal.
    pub fn solid(&self, plane: &Plane, from: f64, to: f64) -> Mesh {
        let points = self.points();
        let normal = plane.normal();
        let place = |p: DVec2, height: f64| plane.point(p) + normal * height;
        let (low, high) = (from.min(to), from.max(to));
        let mut soup: Vec<[DVec3; 3]> = Vec::new();
        for triangle in triangulated(&points) {
            let [a, b, c] = triangle.map(|i| points[i]);
            soup.push([place(a, high), place(b, high), place(c, high)]);
            soup.push([place(a, low), place(c, low), place(b, low)]);
        }
        for (i, &a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            soup.push([place(a, low), place(b, low), place(b, high)]);
            soup.push([place(a, low), place(b, high), place(a, high)]);
        }
        if !plane.outward {
            // Seen from the other side, the points go clockwise.
            for triangle in &mut soup {
                triangle.swap(1, 2);
            }
        }
        Mesh::from_triangle_soup(soup)
    }
}

/// A shape that is not finished yet.
#[derive(Debug, Clone, Default)]
pub struct Drawing {
    pub kind: Kind,
    /// The points clicked so far: at most one, except for polygons.
    pub points: Vec<DVec2>,
    /// Where the next one would be.
    pub cursor: Option<Snapped>,
}

impl Drawing {
    pub fn clear(&mut self) {
        self.points.clear();
        self.cursor = None;
    }

    /// The shape, if the next point were at the cursor. For a polygon, as if it
    /// were closed.
    pub fn pending(&self) -> Option<Outline> {
        let (cursor, &first) = (self.cursor?, self.points.first()?);
        Some(match self.kind {
            Kind::Rectangle => Outline::Rectangle([first, cursor.at]),
            Kind::Circle => Outline::Circle {
                center: first,
                diameter: 2.0 * radius(first, &cursor),
            },
            Kind::Polygon => {
                let mut points = self.points.clone();
                if !points.iter().any(|p| p.distance(cursor.at) < SAME) {
                    points.push(cursor.at);
                }
                Outline::Polygon(points)
            }
        })
    }

    /// Adds the point at the cursor. Returns the shape when it is complete;
    /// the error says why it cannot be.
    pub fn add(&mut self) -> Result<Option<Outline>, &'static str> {
        let Some(cursor) = self.cursor else {
            return Ok(None);
        };
        let Some(&first) = self.points.first() else {
            self.points.push(cursor.at);
            return Ok(None);
        };
        if self.kind != Kind::Polygon {
            // Twice the same point, as with a short drag, is not a shape.
            return Ok(self.pending().filter(|shape| shape.problem().is_none()));
        }
        if cursor.at.distance(first) < SAME {
            return if self.points.len() < 3 {
                Ok(None)
            } else {
                self.closed().map(Some)
            };
        }
        let repeated = self
            .points
            .last()
            .is_some_and(|p| p.distance(cursor.at) < SAME);
        if !repeated {
            self.points.push(cursor.at);
        }
        Ok(None)
    }

    /// The polygon with the points clicked so far.
    pub fn closed(&self) -> Result<Outline, &'static str> {
        let shape = Outline::Polygon(self.points.clone());
        match shape.problem() {
            None => Ok(shape),
            Some(problem) => Err(problem),
        }
    }
}

/// The radius of a circle through the cursor: a whole number of steps, unless
/// the cursor is on something.
fn radius(center: DVec2, cursor: &Snapped) -> f64 {
    match cursor.on {
        Snap::Grid => snap(cursor.pointer.distance(center), cursor.step),
        _ => cursor.at.distance(center),
    }
}

/// Whether two sides of a closed line have a point in common, besides the
/// corner between neighbors.
fn crosses(points: &[DVec2]) -> bool {
    let count = points.len();
    let side = |i: usize| [points[i], points[(i + 1) % count]];
    (0..count).any(|i| {
        (i + 2..count)
            // The last side is a neighbor of the first.
            .filter(|&j| i != 0 || j != count - 1)
            .any(|j| meet(side(i), side(j)))
    })
}

/// Whether two segments touch.
fn meet([a, b]: [DVec2; 2], [c, d]: [DVec2; 2]) -> bool {
    let beside = |p: DVec2, q: DVec2, r: DVec2| {
        let area = (q - p).perp_dot(r - p);
        if area.abs() < SAME * SAME { 0.0 } else { area }
    };
    let (c_side, d_side) = (beside(a, b, c), beside(a, b, d));
    let (a_side, b_side) = (beside(c, d, a), beside(c, d, b));
    if [c_side, d_side, a_side, b_side] == [0.0; 4] {
        // On the same line.
        let (low, high) = (a.min(b), a.max(b));
        let (other_low, other_high) = (c.min(d), c.max(d));
        return low.cmple(other_high).all() && other_low.cmple(high).all();
    }
    c_side * d_side <= 0.0 && a_side * b_side <= 0.0
}

/// The triangles of a counterclockwise line that does not cross itself: one
/// corner after the other is cut off.
fn triangulated(points: &[DVec2]) -> Vec<[usize; 3]> {
    let mut left: Vec<usize> = (0..points.len()).collect();
    let mut triangles = Vec::new();
    while left.len() >= 3 {
        let count = left.len();
        let corner = |i: usize| {
            [
                left[(i + count - 1) % count],
                left[i],
                left[(i + 1) % count],
            ]
        };
        let is_free = |triangle: [usize; 3]| {
            let [a, b, c] = triangle.map(|i| points[i]);
            let inside = |p: DVec2| {
                (b - a).perp_dot(p - a) >= 0.0
                    && (c - b).perp_dot(p - b) >= 0.0
                    && (a - c).perp_dot(p - c) >= 0.0
            };
            (b - a).perp_dot(c - a) > 0.0
                && !left
                    .iter()
                    .any(|i| !triangle.contains(i) && inside(points[*i]))
        };
        // There always is one, apart from rounding.
        let Some(ear) = (0..count).find(|&i| is_free(corner(i))) else {
            break;
        };
        triangles.push(corner(ear));
        left.remove(ear);
    }
    triangles
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(list: &[(f64, f64)]) -> Vec<DVec2> {
        list.iter().map(|&(x, y)| DVec2::new(x, y)).collect()
    }

    fn polygon(list: &[(f64, f64)]) -> Outline {
        Outline::Polygon(points(list))
    }

    fn at(x: f64, y: f64) -> Option<Snapped> {
        let at = DVec2::new(x, y);
        Some(Snapped {
            at,
            pointer: at,
            on: Snap::Grid,
            step: 1.0,
        })
    }

    #[test]
    fn polygons_that_cannot_be_extruded() {
        let bow = polygon(&[(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)]);
        assert_eq!(bow.problem(), Some(CROSSES));
        // A corner on another side.
        let touching = polygon(&[
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (5.0, 0.0),
            (0.0, 10.0),
        ]);
        assert_eq!(touching.problem(), Some(CROSSES));
        let line = polygon(&[(0.0, 0.0), (10.0, 0.0), (4.0, 0.0)]);
        assert_eq!(line.problem(), Some(NO_AREA));
        let arrow = polygon(&[(0.0, 0.0), (10.0, 5.0), (0.0, 10.0), (3.0, 5.0)]);
        assert_eq!(arrow.problem(), None);
    }

    #[test]
    fn hollow_shapes_are_divided_in_triangles() {
        // Clockwise on purpose.
        let shape = polygon(&[
            (0.0, 0.0),
            (0.0, 10.0),
            (4.0, 10.0),
            (4.0, 4.0),
            (10.0, 4.0),
            (10.0, 0.0),
        ]);
        let line = shape.points();
        assert!(outline::double_area(&line) > 0.0);
        let triangles = triangulated(&line);
        assert_eq!(triangles.len(), 4);
        let area: f64 = triangles
            .iter()
            .map(|t| outline::double_area(&t.map(|i| line[i])) / 2.0)
            .sum();
        assert!((area - 64.0).abs() < 1e-9);
        for normal in [DVec3::Z, -DVec3::Z, DVec3::Y, -DVec3::X] {
            let plane = Plane::new(normal, &[DVec3::ZERO]);
            assert!((shape.solid(&plane, 0.0, 5.0).volume() - 320.0).abs() < 1e-6);
            assert!((shape.solid(&plane, 0.0, -5.0).volume() - 320.0).abs() < 1e-6);
        }
    }

    #[test]
    fn drawing_point_by_point() {
        let mut drawing = Drawing {
            kind: Kind::Rectangle,
            ..Drawing::default()
        };
        drawing.cursor = at(5.0, 6.0);
        assert_eq!(drawing.add(), Ok(None));
        // The same point again does nothing.
        assert_eq!(drawing.add(), Ok(None));
        drawing.cursor = at(1.0, 2.0);
        let shape = drawing.add().expect("valid").expect("complete");
        let code = Some((DVec2::new(1.0, 2.0), "square([4, 4]);".to_owned()));
        assert_eq!(shape.code(""), code);

        let mut drawing = Drawing {
            kind: Kind::Circle,
            ..Drawing::default()
        };
        drawing.cursor = at(0.0, 0.0);
        assert_eq!(drawing.add(), Ok(None));
        // Not 4.243: the radius goes by steps too.
        drawing.cursor = at(3.0, 3.0);
        let shape = drawing.add().expect("valid").expect("complete");
        assert_eq!(
            shape.code(", $fn = 64"),
            Some((DVec2::ZERO, "circle(d = 8, $fn = 64);".to_owned()))
        );

        let mut drawing = Drawing {
            kind: Kind::Polygon,
            ..Drawing::default()
        };
        for (x, y) in [(0.0, 0.0), (0.0, 0.0), (8.0, 0.0), (8.0, 0.0), (3.0, 7.0)] {
            drawing.cursor = at(x, y);
            assert_eq!(drawing.add(), Ok(None));
        }
        assert_eq!(drawing.points.len(), 3);
        drawing.cursor = at(0.0, 0.0);
        let shape = drawing.add().expect("valid").expect("complete");
        assert_eq!(
            shape.code(""),
            Some((DVec2::ZERO, "polygon([[0, 0], [8, 0], [3, 7]]);".to_owned()))
        );
    }
}
