//! The objects a mesh is made of: which copy of a shape a triangle belongs
//! to, where that copy is, and which side of it was hit. Read by the direct
//! modeling tools; the mesher fills it in.

use glam::{DMat4, DVec2, DVec3};

use crate::csg::SourceRef;
use crate::{cos_degrees, sin_degrees};

/// One evaluated copy of an object. The same code run three times by a `for`
/// gives three instances.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instance {
    /// Index of its code in the mesher's list of sources.
    pub source: u32,
    /// From the shape's own coordinates to the model's. Includes the scaling
    /// of any `resize()` around it.
    pub placement: DMat4,
    /// The shape, before `placement`.
    pub shape: InstanceShape,
    /// Whether the object is taken away from the model: it is in the second
    /// or a later child of a `difference()`. Being subtracted from something
    /// that is itself subtracted cancels out.
    pub subtracted: bool,
    /// Its place in the mesher's list of [`Occurrence`]s.
    pub occurrence: u32,
    /// Whether a `resize()` around it decides its final size: changing the
    /// numbers of the shape then has no (or an unexpected) effect.
    pub resized: bool,
}

/// One evaluation of a statement: a statement in the body of a loop, or of a
/// module called several times, has several. Following `parent` gives the
/// statements around it, up to the top level of the program.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Occurrence {
    pub source: SourceRef,
    /// Index of the occurrence this one is under.
    pub parent: Option<u32>,
    /// From the coordinates the statement is written in, those of a
    /// transformation added around it, to the model's.
    pub placement: DMat4,
}

/// What an [`Instance`] is, in its own coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InstanceShape {
    /// From the origin to `size`, or around the origin when `center`.
    Cube {
        size: DVec3,
        center: bool,
    },
    /// Along Z, from 0 to `h` or around the origin when `center`; `r1` is
    /// the radius at the bottom.
    Cylinder {
        h: f64,
        r1: f64,
        r2: f64,
        center: bool,
    },
    Sphere {
        r: f64,
    },
    /// A 2D shape swept for `height` along `direction` (unit length, upwards;
    /// +Z unless the code says otherwise). Both ends are horizontal.
    LinearExtrude {
        height: f64,
        direction: DVec3,
        center: bool,
        twist: f64,
        /// Scale of the top end.
        scale: DVec2,
    },
    /// A 2D shape turned around Z by `angle` degrees, beginning at `start`.
    RotateExtrude {
        angle: f64,
        start: f64,
    },
    /// Anything else (polyhedra, imported files, 2D objects), and the results of
    /// operations that replace their children's shape (`hull()`,
    /// `minkowski()`).
    Other,
}

/// One evaluated copy of a `square()`, `circle()` or `polygon()`, wherever it
/// is used: on its own, or in an extrusion.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// Its place in the mesher's list of [`Occurrence`]s.
    pub occurrence: u32,
    /// From the shape's own coordinates to the model's. In an extrusion, to
    /// where the shape would be without it: for `linear_extrude()`, on the
    /// plane from which the height is measured.
    pub placement: DMat4,
    /// The shape, before `placement`.
    pub shape: DrawingShape,
    /// Whether a `resize()` around it decides its final size.
    pub resized: bool,
}

/// What a [`Drawing`] is, in its own coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawingShape {
    /// From the origin to `size`, or around the origin when `center`.
    Square {
        size: DVec2,
        center: bool,
    },
    Circle {
        r: f64,
    },
    Polygon {
        points: Vec<DVec2>,
        /// The outlines, as indices into `points`; without them, one goes
        /// through all the points.
        paths: Option<Vec<Vec<usize>>>,
    },
}

/// A side of an [`InstanceShape`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// Sides of a cube.
    PosX,
    NegX,
    PosY,
    NegY,
    /// Upper side (+Z) of a cube, a cylinder or a linear extrusion.
    Top,
    /// Lower side (-Z) of a cube, a cylinder or a linear extrusion.
    Bottom,
    /// Around the axis of a cylinder, the walls of an extrusion (also those
    /// of its holes), the whole surface of a sphere.
    Lateral,
    /// First end of a partial rotational extrusion.
    Start,
    /// Last end of a partial rotational extrusion.
    End,
}

/// Where a point of the model is on an instance: see [`Instance::locate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SideHit {
    pub side: Side,
    /// The point, in the shape's own coordinates.
    pub point: DVec3,
    /// Unit normal in the shape's own coordinates, pointing out of the shape
    /// (so into the solid material around a hole).
    pub normal: DVec3,
}

/// Cosine of the largest angle between a flat side and the normal given for
/// it.
const ALIGNED: f64 = 0.99;

/// Largest horizontal part of the normal of an extrusion's end. Small, since
/// the walls of a low extrusion that shrinks a lot are almost horizontal.
const HORIZONTAL: f64 = 1e-3;

impl Instance {
    /// Tells which side of the shape `point` is on, given the outward normal
    /// of the model there (any length), both in the model's coordinates.
    /// `None` when the shape is [`InstanceShape::Other`], when the placement
    /// flattens it, or when no side matches.
    pub fn locate(&self, point: DVec3, normal: DVec3) -> Option<SideHit> {
        let m = &self.placement;
        if !m.is_finite() || m.determinant() == 0.0 {
            return None;
        }
        let inverse = m.inverse();
        let local = inverse.transform_point3(point);
        // The inverse of the way normals follow a transformation; it is
        // right for mirrored placements too.
        let mut n = DVec3::new(
            m.x_axis.truncate().dot(normal),
            m.y_axis.truncate().dot(normal),
            m.z_axis.truncate().dot(normal),
        )
        .normalize_or_zero();
        if self.subtracted {
            // The model's outside is the inside of the removed shape.
            n = -n;
        }
        if !local.is_finite() || n == DVec3::ZERO {
            return None;
        }
        // Rounding in the shape itself, and of large model coordinates seen
        // from a small shape.
        let magnify = [inverse.x_axis, inverse.y_axis, inverse.z_axis]
            .iter()
            .map(|c| c.truncate().length())
            .fold(0.0, f64::max);
        let extent = self.shape.extent().unwrap_or_else(|| local.length());
        let tolerance = 1e-6 * extent + 1e-9 * point.length() * magnify;
        let side = self.shape.side_at(local, n, tolerance)?;
        Some(SideHit {
            side,
            point: local,
            normal: n,
        })
    }
}

impl InstanceShape {
    /// Size used to scale tolerances, when the shape has one.
    fn extent(&self) -> Option<f64> {
        match *self {
            Self::Cube { size, .. } => Some(size.max_element()),
            Self::Cylinder { h, r1, r2, .. } => Some(h.max(r1).max(r2)),
            Self::Sphere { r } => Some(r),
            Self::LinearExtrude { height, .. } => Some(height),
            Self::RotateExtrude { .. } | Self::Other => None,
        }
    }

    /// The side `point` is on, where the unit normal out of the shape is
    /// `normal`, both in the shape's own coordinates. Points further than
    /// `tolerance` from a flat side are not on it.
    pub fn side_at(&self, point: DVec3, normal: DVec3, tolerance: f64) -> Option<Side> {
        let near = |a: f64, b: f64| (a - b).abs() <= tolerance;
        let horizontal = normal.x.hypot(normal.y);
        match *self {
            Self::Cube { size, center } => {
                let sides = [
                    [Side::NegX, Side::PosX],
                    [Side::NegY, Side::PosY],
                    [Side::Bottom, Side::Top],
                ];
                let axis = (0..3).find(|&i| normal[i].abs() >= ALIGNED)?;
                let positive = normal[axis] > 0.0;
                let (lo, hi) = span(size[axis], center);
                near(point[axis], if positive { hi } else { lo })
                    .then_some(sides[axis][usize::from(positive)])
            }
            Self::Cylinder { h, r1, r2, center } => {
                // The wall of a cone leans by this much at most.
                let wall = h / h.hypot(r1 - r2);
                if horizontal >= wall * 0.5 {
                    return Some(Side::Lateral);
                }
                let (lo, hi) = span(h, center);
                if normal.z > 0.0 {
                    (r2 > 0.0 && near(point.z, hi)).then_some(Side::Top)
                } else {
                    (r1 > 0.0 && near(point.z, lo)).then_some(Side::Bottom)
                }
            }
            Self::Sphere { .. } => Some(Side::Lateral),
            Self::LinearExtrude {
                height,
                direction,
                center,
                ..
            } => {
                let (lo, hi) = span(height * direction.z, center);
                Some(if horizontal > HORIZONTAL {
                    Side::Lateral
                } else if normal.z > 0.0 && near(point.z, hi) {
                    Side::Top
                } else if normal.z < 0.0 && near(point.z, lo) {
                    Side::Bottom
                } else {
                    Side::Lateral
                })
            }
            Self::RotateExtrude { angle, start } => {
                if angle.abs() >= 360.0 {
                    return Some(Side::Lateral);
                }
                // An end lies in the half plane at its angle. The profile may
                // be on the negative side of the axis: it then moves the
                // other way.
                let at_end = |degrees: f64, outward: f64| {
                    let (c, s) = (cos_degrees(degrees), sin_degrees(degrees));
                    let along = DVec3::new(-s, c, 0.0);
                    let side = if point.x * c + point.y * s >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                    near(point.dot(along), 0.0)
                        && normal.dot(along) * side * outward * angle.signum() >= ALIGNED
                };
                Some(if at_end(start, -1.0) {
                    Side::Start
                } else if at_end(start + angle, 1.0) {
                    Side::End
                } else {
                    Side::Lateral
                })
            }
            Self::Other => None,
        }
    }
}

/// First and last coordinate of a length along an axis.
fn span(length: f64, center: bool) -> (f64, f64) {
    if center {
        (-length / 2.0, length / 2.0)
    } else {
        (0.0, length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x, y, z)
    }

    fn instance(shape: InstanceShape, placement: DMat4) -> Instance {
        Instance {
            source: 0,
            placement,
            occurrence: 0,
            shape,
            subtracted: false,
            resized: false,
        }
    }

    fn side(shape: InstanceShape, point: DVec3, normal: DVec3) -> Option<Side> {
        instance(shape, DMat4::IDENTITY)
            .locate(point, normal)
            .map(|hit| hit.side)
    }

    const CUBE: InstanceShape = InstanceShape::Cube {
        size: DVec3::new(2.0, 4.0, 6.0),
        center: false,
    };

    #[test]
    fn cube_sides() {
        let cases = [
            (v(2.0, 1.0, 1.0), DVec3::X, Side::PosX),
            (v(0.0, 1.0, 1.0), -DVec3::X, Side::NegX),
            (v(1.0, 4.0, 1.0), DVec3::Y, Side::PosY),
            (v(1.0, 0.0, 1.0), -DVec3::Y, Side::NegY),
            (v(1.0, 1.0, 6.0), DVec3::Z, Side::Top),
            (v(1.0, 1.0, 0.0), -DVec3::Z, Side::Bottom),
        ];
        let centered = InstanceShape::Cube {
            size: v(2.0, 4.0, 6.0),
            center: true,
        };
        for (p, n, expected) in cases {
            assert_eq!(side(CUBE, p, n), Some(expected));
            assert_eq!(side(centered, p - v(1.0, 2.0, 3.0), n), Some(expected));
            // Not on that side, or a normal that no side has.
            assert_eq!(side(CUBE, p + n * 0.5, n), None);
            assert_eq!(side(CUBE, p, DVec3::ONE), None);
            assert_eq!(side(CUBE, p, DVec3::ZERO), None);
        }
    }

    #[test]
    fn placement_is_undone() {
        // Rotated, mirrored and scaled unevenly.
        let placement = DMat4::from_translation(v(100.0, -50.0, 7.0))
            * DMat4::from_rotation_z(0.7)
            * DMat4::from_scale(v(-3.0, 0.5, 2.0))
            * DMat4::from_rotation_x(0.4);
        let cube = instance(CUBE, placement);
        let normals = placement.inverse().transpose();
        for (p, n, expected) in [
            (v(2.0, 1.0, 1.0), DVec3::X, Side::PosX),
            (v(1.0, 0.0, 1.0), -DVec3::Y, Side::NegY),
            (v(1.0, 1.0, 6.0), DVec3::Z, Side::Top),
        ] {
            let world = placement.transform_point3(p);
            let normal = (normals * n.extend(0.0)).truncate();
            let hit = cube.locate(world, normal).expect("a side");
            assert_eq!(hit.side, expected);
            assert!(hit.point.abs_diff_eq(p, 1e-9), "{hit:?}");
            assert!(hit.normal.abs_diff_eq(n, 1e-9), "{hit:?}");
            // A hole: the model's normal points into the removed cube.
            let hole = Instance {
                subtracted: true,
                ..cube
            };
            assert_eq!(hole.locate(world, -normal), Some(hit));
        }
        let flat = instance(CUBE, DMat4::from_scale(v(1.0, 1.0, 0.0)));
        assert_eq!(flat.locate(DVec3::ZERO, DVec3::Z), None);
    }

    #[test]
    fn cylinder_sides() {
        let cylinder = |h, r1, r2, center| InstanceShape::Cylinder { h, r1, r2, center };
        let plain = cylinder(4.0, 1.0, 1.0, false);
        assert_eq!(side(plain, v(0.2, 0.0, 4.0), DVec3::Z), Some(Side::Top));
        assert_eq!(side(plain, v(0.2, 0.0, 0.0), -DVec3::Z), Some(Side::Bottom));
        assert_eq!(side(plain, v(1.0, 0.0, 2.0), DVec3::X), Some(Side::Lateral));
        assert_eq!(side(plain, v(0.2, 0.0, 2.0), DVec3::Z), None);
        let centered = cylinder(4.0, 1.0, 1.0, true);
        assert_eq!(side(centered, v(0.2, 0.0, 2.0), DVec3::Z), Some(Side::Top));
        // A very flat cone: its wall is almost horizontal.
        let cone = cylinder(0.01, 10.0, 0.0, false);
        let slope = v(0.01, 0.0, 10.0);
        assert_eq!(side(cone, v(5.0, 0.0, 0.005), slope), Some(Side::Lateral));
        assert_eq!(side(cone, v(5.0, 0.0, 0.0), -DVec3::Z), Some(Side::Bottom));
    }

    #[test]
    fn linear_extrusion_sides() {
        let extrusion = |direction, center| InstanceShape::LinearExtrude {
            height: 10.0,
            direction,
            center,
            twist: 0.0,
            scale: DVec2::ONE,
        };
        let straight = extrusion(DVec3::Z, false);
        assert_eq!(
            side(straight, v(50.0, 3.0, 10.0), DVec3::Z),
            Some(Side::Top)
        );
        assert_eq!(
            side(straight, v(50.0, 3.0, 0.0), -DVec3::Z),
            Some(Side::Bottom)
        );
        assert_eq!(
            side(straight, v(50.0, 3.0, 5.0), DVec3::Y),
            Some(Side::Lateral)
        );
        // Leaning: the ends stay horizontal, `height` runs along the lean.
        let leaning = extrusion(v(0.6, 0.0, 0.8), true);
        assert_eq!(side(leaning, v(3.0, 0.0, 4.0), DVec3::Z), Some(Side::Top));
        assert_eq!(
            side(leaning, v(-3.0, 0.0, -4.0), -DVec3::Z),
            Some(Side::Bottom)
        );
        assert_eq!(
            side(leaning, v(0.0, 0.0, 0.0), v(0.8, 0.0, -0.6)),
            Some(Side::Lateral)
        );
    }

    #[test]
    fn rotational_extrusion_sides() {
        let turned = |angle, start| InstanceShape::RotateExtrude { angle, start };
        let half = turned(180.0, 0.0);
        assert_eq!(side(half, v(5.0, 0.0, 1.0), -DVec3::Y), Some(Side::Start));
        assert_eq!(side(half, v(-5.0, 0.0, 1.0), -DVec3::Y), Some(Side::End));
        assert_eq!(side(half, v(0.0, 6.0, 1.0), DVec3::Y), Some(Side::Lateral));
        let back = turned(-90.0, 0.0);
        assert_eq!(side(back, v(5.0, 0.0, 1.0), DVec3::Y), Some(Side::Start));
        assert_eq!(side(back, v(0.0, -5.0, 1.0), -DVec3::X), Some(Side::End));
        // The profile on the negative side of the axis.
        let quarter = turned(90.0, 0.0);
        assert_eq!(
            side(quarter, v(-5.0, 0.0, 1.0), DVec3::Y),
            Some(Side::Start)
        );
        assert_eq!(side(quarter, v(0.0, -5.0, 1.0), DVec3::X), Some(Side::End));
        let full = turned(360.0, 0.0);
        assert_eq!(side(full, v(5.0, 0.0, 1.0), -DVec3::Y), Some(Side::Lateral));
    }

    #[test]
    fn sphere_and_other() {
        let sphere = InstanceShape::Sphere { r: 2.0 };
        assert_eq!(
            side(sphere, v(0.0, 0.0, 2.0), DVec3::Z),
            Some(Side::Lateral)
        );
        assert_eq!(side(InstanceShape::Other, DVec3::ZERO, DVec3::Z), None);
    }
}
