//! Circle tessellation settings (`$fn`, `$fa`, `$fs`) and trigonometry in
//! degrees with OpenSCAD's exact values at special angles.

use geometry::csg::Segments;

/// Radii below this produce the minimum fragment count (2^-20, OpenSCAD's
/// fine grid).
const GRID_FINE: f64 = 1.0 / 1_048_576.0;

/// Number of fragments for a full circle of radius `r`, following the
/// formula in the OpenSCAD manual: `$fn` when positive (at least 3),
/// otherwise `ceil(max(min(360 / $fa, r * 2 * PI / $fs), 5))`.
pub fn fragments(r: f64, seg: &Segments) -> u32 {
    if r.is_nan() || r < GRID_FINE || !r.is_finite() {
        return 3;
    }
    if seg.fn_ > 0.0 {
        return if seg.fn_ >= 3.0 {
            clamp_count(seg.fn_.floor())
        } else {
            3
        };
    }
    let n = (360.0 / seg.fa)
        .min(r * 2.0 * std::f64::consts::PI / seg.fs)
        .max(5.0)
        .ceil();
    clamp_count(n)
}

/// Converts a (possibly huge or NaN) count to `u32`, saturating at a sane
/// limit so that absurd `$fn` values cannot exhaust memory.
pub fn clamp_count(n: f64) -> u32 {
    const MAX: f64 = 1_000_000.0;
    if n.is_nan() {
        3
    } else {
        n.clamp(0.0, MAX) as u32
    }
}

pub use geometry::{cos_degrees, sin_degrees};

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(fn_: f64, fa: f64, fs: f64) -> Segments {
        Segments { fn_, fa, fs }
    }

    #[test]
    fn manual_formula() {
        let default = Segments::default();
        // r = 1: 2 * PI / 2 = 3.14 -> clamped to 5.
        assert_eq!(fragments(1.0, &default), 5);
        // r = 10: min(30, 31.4) = 30.
        assert_eq!(fragments(10.0, &default), 30);
        assert_eq!(fragments(5.0, &default), 16);
        assert_eq!(fragments(1.0, &seg(8.0, 12.0, 2.0)), 8);
        assert_eq!(fragments(1.0, &seg(2.0, 12.0, 2.0)), 3);
        assert_eq!(fragments(1.0, &seg(7.9, 12.0, 2.0)), 7);
        assert_eq!(fragments(1.0, &seg(0.0, 1.0, 0.1)), 63);
        // Tiny radii.
        assert_eq!(fragments(0.0, &default), 3);
        assert_eq!(fragments(1e-7, &seg(32.0, 12.0, 2.0)), 3);
    }

    #[test]
    fn exact_angles() {
        assert_eq!(sin_degrees(30.0), 0.5);
        assert_eq!(cos_degrees(60.0), 0.5);
        assert_eq!(cos_degrees(90.0), 0.0);
        assert_eq!(sin_degrees(180.0).to_bits(), (-0.0f64).to_bits());
    }
}
