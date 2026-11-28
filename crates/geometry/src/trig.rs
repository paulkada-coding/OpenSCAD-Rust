//! Trigonometry in degrees, matching OpenSCAD's vertex coordinates bit for
//! bit: the angle is reduced to the first octant by symmetry, exact values
//! are used at 0°, 30°, 45°, 60° and 90°, and otherwise the correctly
//! rounded sine or cosine of the angle is computed in double-double
//! arithmetic with radians `a * (PI / 180)`.

/// Reduces `x` to `[0, 90]`; returns the angle and the signs of its sine
/// and cosine.
fn reduce(x: f64) -> (f64, bool, bool) {
    let mut a = x % 360.0;
    if a < 0.0 {
        a += 360.0;
    }
    let (mut sin_neg, mut cos_neg) = (false, false);
    if a >= 180.0 {
        a -= 180.0;
        sin_neg = true;
        cos_neg = true;
    }
    if a > 90.0 {
        a = 180.0 - a;
        cos_neg = !cos_neg;
    }
    (a, sin_neg, cos_neg)
}

/// Sine of an angle in `[0, 90]` degrees.
fn sin_first_quadrant(a: f64) -> f64 {
    match a {
        0.0 => 0.0,
        30.0 => 0.5,
        45.0 => std::f64::consts::FRAC_1_SQRT_2,
        60.0 => 0.866_025_403_784_438_6,
        90.0 => 1.0,
        _ if a > 45.0 => dd::cos((90.0 - a) * (std::f64::consts::PI / 180.0)),
        _ => dd::sin(a * (std::f64::consts::PI / 180.0)),
    }
}

fn signed(v: f64, negative: bool) -> f64 {
    if negative { -v } else { v }
}

/// Sine in degrees, matching OpenSCAD's exact special angles and zero signs.
pub fn sin_degrees(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    if x == 0.0 {
        return x;
    }
    let (a, sin_neg, _) = reduce(x);
    signed(sin_first_quadrant(a), sin_neg)
}

/// Cosine in degrees, matching OpenSCAD's exact special angles and zero signs.
pub fn cos_degrees(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let (a, _, cos_neg) = reduce(x);
    signed(sin_first_quadrant(90.0 - a), cos_neg)
}

/// Correctly rounded sine and cosine for `|x| <= PI / 4`, evaluated in
/// double-double arithmetic.
mod dd {
    #[derive(Clone, Copy)]
    struct Dd(f64, f64);

    fn two_sum(a: f64, b: f64) -> Dd {
        let s = a + b;
        let bb = s - a;
        Dd(s, (a - (s - bb)) + (b - bb))
    }

    fn add(a: Dd, b: Dd) -> Dd {
        let s = two_sum(a.0, b.0);
        let t = two_sum(a.1, b.1);
        let s = two_sum(s.0, s.1 + t.0);
        two_sum(s.0, s.1 + t.1)
    }

    fn mul(a: Dd, b: Dd) -> Dd {
        let p = a.0 * b.0;
        let e = a.0.mul_add(b.0, -p);
        two_sum(p, e + (a.0 * b.1 + a.1 * b.0))
    }

    fn div_int(a: Dd, n: f64) -> Dd {
        let q1 = a.0 / n;
        let p = q1 * n;
        let e = q1.mul_add(n, -p);
        let r = add(a, Dd(-p, -e));
        let q2 = r.0 / n;
        two_sum(q1, q2)
    }

    /// Sum of the Taylor series `sum (-1)^k x^(2k + first) / (2k + first)!`.
    fn series(x: f64, first: u32) -> f64 {
        let x = Dd(x, 0.0);
        let x2 = mul(x, x);
        let mut term = if first == 1 { x } else { Dd(1.0, 0.0) };
        let mut sum = term;
        for k in 1..16u32 {
            let n = 2 * k + first - 1;
            term = div_int(mul(term, x2), -f64::from(n * (n + 1)));
            sum = add(sum, term);
            if term.0.abs() < 1e-40 {
                break;
            }
        }
        sum.0 + sum.1
    }

    pub fn sin(x: f64) -> f64 {
        series(x, 1)
    }

    pub fn cos(x: f64) -> f64 {
        series(x, 0)
    }
}
