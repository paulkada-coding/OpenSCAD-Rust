//! Conversions between the model's axes and the coordinates a transformation
//! is written in, those of the statements around it.

use geometry::glam::{DMat3, DMat4, DVec3, DVec4};
use geometry::{cos_degrees, sin_degrees};
use scad_syntax::edit::Transform;

/// Numbers in the code have six decimals: smaller parts are noise, and would
/// make a movement along one axis look like one along three.
const DECIMALS: f64 = 1e6;
/// How much the lengths of the axes of a placement may differ, relatively, for
/// it to count as keeping shapes.
const SAME_LENGTH: f64 = 1e-6;

/// The rotation, scaling and mirroring of a placement; `None` when it
/// flattens objects.
fn linear(placement: &DMat4) -> Option<DMat3> {
    let m = DMat3::from_mat4(*placement);
    let size = m.x_axis.length() * m.y_axis.length() * m.z_axis.length();
    (m.is_finite() && m.determinant().abs() > 1e-12 * size && size > 0.0).then_some(m)
}

/// Where `rotate_extrude()` puts its drawing at an angle: X goes away from the
/// axis, Y goes up.
pub fn upright(degrees: f64) -> DMat4 {
    let out = DVec3::new(cos_degrees(degrees), sin_degrees(degrees), 0.0);
    // Its own Z only gives it a thickness, which it does not have.
    let across = out.cross(DVec3::Z);
    DMat4::from_cols(
        out.extend(0.0),
        DVec3::Z.extend(0.0),
        across.extend(0.0),
        DVec4::W,
    )
}

/// Whether a placement can be undone, so that a change of the model can be
/// written inside it.
pub fn is_invertible(placement: &DMat4) -> bool {
    linear(placement).is_some()
}

/// Whether a placement keeps shapes: rotations, mirrorings and the same scale
/// along every axis.
fn keeps_shapes(m: &DMat3) -> bool {
    let square = m.transpose() * *m;
    let scale = square.x_axis.x;
    square.abs_diff_eq(
        DMat3::from_diagonal(DVec3::splat(scale)),
        SAME_LENGTH * scale,
    )
}

fn rounded(v: DVec3) -> [f64; 3] {
    // Adding zero turns `-0` into `0`.
    v.to_array()
        .map(|x| (x * DECIMALS).round() / DECIMALS + 0.0)
}

/// How many times larger objects are in the model than inside a placement that
/// keeps shapes; `None` for the others.
pub fn scale_of(placement: &DMat4) -> Option<f64> {
    let m = linear(placement).filter(keeps_shapes)?;
    Some(m.x_axis.length())
}

/// A movement of the model, in the coordinates of a placement.
pub fn movement_inside(placement: &DMat4, movement: DVec3) -> Option<[f64; 3]> {
    Some(rounded(linear(placement)?.inverse() * movement))
}

/// A rotation of the model around an axis, as the angles of `rotate()` in the
/// coordinates of a placement. `None` when it would not be a rotation there
/// (in something stretched).
pub fn rotation_inside(placement: &DMat4, axis: DVec3, degrees: f64) -> Option<[f64; 3]> {
    let m = linear(placement).filter(keeps_shapes)?;
    let turn = turn_around(axis, degrees);
    Some(angles_of(&(m.inverse() * turn * m)))
}

/// The normal of a mirror plane of the model in the coordinates of a placement.
/// `None` like for [`rotation_inside`].
pub fn normal_inside(placement: &DMat4, normal: DVec3) -> Option<[f64; 3]> {
    let m = linear(placement).filter(keeps_shapes)?;
    let mut inside = DVec3::from_array(rounded((m.inverse() * normal).normalize()));
    // `mirror([1, 0, 0])` rather than `mirror([-1, 0, 0])`.
    let first = inside.to_array().into_iter().find(|x| *x != 0.0);
    if first.is_some_and(|x| x < 0.0) {
        inside = -inside;
    }
    Some(rounded(inside))
}

/// Rotation by an angle around a unit vector (Rodrigues' formula), exact
/// around the coordinate axes at multiples of 30 and 45 degrees.
fn turn_around(axis: DVec3, degrees: f64) -> DMat3 {
    let (s, c) = (sin_degrees(degrees), cos_degrees(degrees));
    let turned = |v: DVec3| v * c + axis.cross(v) * s + axis * (axis.dot(v) * (1.0 - c));
    DMat3::from_cols(turned(DVec3::X), turned(DVec3::Y), turned(DVec3::Z))
}

/// The angles that `rotate([x, y, z])` needs for a rotation: around X, then Y,
/// then Z. Of the two solutions, the one that turns around fewer axes.
fn angles_of(m: &DMat3) -> [f64; 3] {
    let (x, y, z) = (m.x_axis, m.y_axis, m.z_axis);
    let cos_y = x.x.hypot(x.y);
    let first = if cos_y > 1e-9 {
        DVec3::new(
            y.z.atan2(z.z).to_degrees(),
            (-x.z).atan2(cos_y).to_degrees(),
            x.y.atan2(x.x).to_degrees(),
        )
    } else {
        // X ends up along Z: turning around X and Z is the same thing.
        DVec3::new(
            (-z.y).atan2(y.y).to_degrees(),
            (-x.z).atan2(cos_y).to_degrees(),
            0.0,
        )
    };
    let other = |a: f64| if a > 0.0 { a - 180.0 } else { a + 180.0 };
    let second = DVec3::new(other(first.x), other(-first.y), other(first.z));
    let turns = |v: &[f64; 3]| v.iter().filter(|a| **a % 360.0 != 0.0).count();
    let (first, second) = (rounded(first), rounded(second));
    if turns(&second) < turns(&first) {
        second
    } else {
        first
    }
}

/// What a transformation written in the code does.
pub fn matrix_of(transform: &Transform) -> DMat4 {
    match transform {
        Transform::Translate(v) => DMat4::from_translation(DVec3::from_array(*v)),
        Transform::Rotate([x, y, z]) => DMat4::from_mat3(
            turn_around(DVec3::Z, *z) * turn_around(DVec3::Y, *y) * turn_around(DVec3::X, *x),
        ),
        Transform::Scale(v) => DMat4::from_scale(DVec3::from_array(*v)),
        Transform::Mirror(v) => {
            let normal = DVec3::from_array(*v).normalize_or_zero();
            let mirrored = |v: DVec3| v - normal * (2.0 * normal.dot(v));
            DMat4::from_mat3(DMat3::from_cols(
                mirrored(DVec3::X),
                mirrored(DVec3::Y),
                mirrored(DVec3::Z),
            ))
        }
        Transform::Color(_) => DMat4::IDENTITY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: DMat4, b: DMat4) -> bool {
        a.abs_diff_eq(b, 1e-5)
    }

    /// Placements that keep shapes.
    fn placements() -> Vec<DMat4> {
        let moved = DMat4::from_translation(DVec3::new(3.0, -4.0, 5.0));
        let turned = matrix_of(&Transform::Rotate([20.0, 130.0, -75.0]));
        vec![
            DMat4::IDENTITY,
            moved,
            turned * moved,
            moved * turned * DMat4::from_scale(DVec3::splat(2.5)),
            turned * matrix_of(&Transform::Mirror([1.0, 2.0, 0.0])) * moved,
            DMat4::from_scale(DVec3::new(-1.0, 1.0, 1.0)),
        ]
    }

    /// What a change of the code does to the model's directions.
    fn outside(placement: DMat4, transform: &Transform) -> DMat4 {
        let mut linear = placement;
        linear.w_axis = DMat4::IDENTITY.w_axis;
        linear * matrix_of(transform) * linear.inverse()
    }

    #[test]
    fn rotations_and_mirrors_act_in_the_model() {
        for placement in placements() {
            for axis in [DVec3::X, DVec3::Y, DVec3::Z, DVec3::ONE.normalize()] {
                for degrees in [30.0, 90.0, -90.0, 135.0, 180.0, -7.5] {
                    let angles = rotation_inside(&placement, axis, degrees).expect("angles");
                    let found = outside(placement, &Transform::Rotate(angles));
                    let expected = DMat4::from_mat3(turn_around(axis, degrees));
                    assert!(near(found, expected), "{axis} {degrees}: {angles:?}");
                }
                let normal = normal_inside(&placement, axis).expect("normal");
                let found = outside(placement, &Transform::Mirror(normal));
                let expected = matrix_of(&Transform::Mirror(axis.to_array()));
                assert!(near(found, expected), "{axis}: {normal:?}");
            }
        }
        // Glam agrees on the direction of rotation.
        let turn = DMat4::from_mat3(turn_around(DVec3::Y, 40.0));
        assert!(near(turn, DMat4::from_rotation_y(40_f64.to_radians())));
    }

    #[test]
    fn angles_are_simple() {
        for degrees in [15.0, 90.0, 120.0, -170.0] {
            for (i, axis) in DVec3::AXES.into_iter().enumerate() {
                let mut expected = [0.0; 3];
                expected[i] = degrees;
                let found = rotation_inside(&DMat4::IDENTITY, axis, degrees).expect("angles");
                assert_eq!(found, expected);
            }
        }
        let quarter = matrix_of(&Transform::Rotate([0.0, 0.0, 90.0]));
        // Around the model's Y, inside something turned by a quarter.
        assert_eq!(
            rotation_inside(&quarter, DVec3::Y, 30.0),
            Some([30.0, 0.0, 0.0])
        );
        assert_eq!(normal_inside(&quarter, DVec3::X), Some([0.0, 1.0, 0.0]));
        assert_eq!(
            movement_inside(&quarter, DVec3::X * 5.0),
            Some([0.0, -5.0, 0.0])
        );
    }

    #[test]
    fn stretched_and_flat_placements() {
        let stretched = DMat4::from_scale(DVec3::new(2.0, 1.0, 1.0));
        assert_eq!(
            movement_inside(&stretched, DVec3::ONE),
            Some([0.5, 1.0, 1.0])
        );
        assert_eq!(rotation_inside(&stretched, DVec3::Z, 30.0), None);
        assert_eq!(normal_inside(&stretched, DVec3::X), None);
        let flat = DMat4::from_scale(DVec3::new(1.0, 1.0, 0.0));
        assert!(!is_invertible(&flat));
        assert_eq!(movement_inside(&flat, DVec3::X), None);
        // Small is not flat.
        assert!(is_invertible(&DMat4::from_scale(DVec3::splat(1e-3))));
    }
}
