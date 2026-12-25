//! `linear_extrude` and `rotate_extrude` as exact polygon meshes.

use std::collections::HashMap;

use geometry::csg::Segments;
use geometry::glam::{DVec2, DVec3};

use crate::fragments::{clamp_count, cos_degrees, fragments, sin_degrees};
use crate::planar::Planar;
use crate::polyset::PolySet;

pub struct LinearParams {
    pub height: f64,
    pub direction: Option<DVec3>,
    pub center: bool,
    pub twist: f64,
    pub slices: Option<f64>,
    pub segments: Option<f64>,
    pub scale: DVec2,
    pub tessellation: Segments,
}

/// Builds a mesh while merging vertices with identical coordinates (rings
/// collapsed by a zero scale, points on the rotation axis).
struct Builder {
    ps: PolySet,
    index: HashMap<[u64; 3], u32>,
}

impl Builder {
    fn new() -> Self {
        Self {
            ps: PolySet::default(),
            index: HashMap::new(),
        }
    }

    fn vertex(&mut self, p: DVec3) -> u32 {
        let p = p + DVec3::ZERO;
        let key = [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        *self.index.entry(key).or_insert_with(|| {
            self.ps.vertices.push(p);
            (self.ps.vertices.len() - 1) as u32
        })
    }

    /// Adds a face, dropping repeated vertices; degenerate faces vanish.
    fn face(&mut self, f: &[u32]) {
        let mut out: Vec<u32> = Vec::with_capacity(f.len());
        for &v in f {
            if out.last() != Some(&v) {
                out.push(v);
            }
        }
        while out.len() > 1 && out.first() == out.last() {
            out.pop();
        }
        if out.len() >= 3 {
            self.ps.faces.push(out);
        }
    }

    /// Flips every face if the mesh came out inside-out.
    fn finish(mut self) -> PolySet {
        if self.ps.triangulate().volume() < 0.0 {
            for f in &mut self.ps.faces {
                f.reverse();
            }
        }
        self.ps
    }
}

/// Whether the side walls are curved (twist or non-uniform scale), which
/// makes OpenSCAD slice the extrusion and subdivide the polygon edges.
fn is_curved(p: &LinearParams) -> bool {
    p.twist != 0.0 || p.scale.x != p.scale.y
}

/// Position of a profile point at fraction `i / n` of the extrusion (XY).
fn slice_point(q: DVec2, p: &LinearParams, scale: DVec2, i: f64, n: f64) -> DVec2 {
    let angle = -p.twist * i / n;
    let s = DVec2::ONE + (scale - DVec2::ONE) * i / n;
    let (c, sn) = (cos_degrees(angle), sin_degrees(angle));
    let q = q * s;
    DVec2::new(c * q.x - sn * q.y, sn * q.x + c * q.y)
}

/// Number of slices OpenSCAD uses when `slices` is not given (fitted to
/// its output): one for straight walls; otherwise enough for `$fa` per
/// slice of twist (`$fn * twist / 360` with `$fn`) and for `$fs` along the
/// longest path a vertex travels, whichever is smaller.
fn default_slices(region: &Planar, p: &LinearParams, scale: DVec2) -> u32 {
    if !is_curved(p) {
        return 1;
    }
    let seg = &p.tessellation;
    let twist = p.twist.abs();
    if seg.fn_ > 0.0 {
        let n = if twist > 0.0 {
            (seg.fn_.max(3.0) * twist / 360.0).ceil()
        } else {
            seg.fn_.max(3.0).floor()
        };
        return clamp_count(n).max(1);
    }
    // Longest vertex path, integrated numerically.
    const STEPS: u32 = 64;
    let mut longest: f64 = 0.0;
    for &q in region.contours.iter().flatten() {
        let mut len = 0.0;
        let mut prev = q.extend(0.0);
        for k in 1..=STEPS {
            let (k, n) = (f64::from(k), f64::from(STEPS));
            let cur = slice_point(q, p, scale, k, n).extend(p.height * k / n);
            len += cur.distance(prev);
            prev = cur;
        }
        longest = longest.max(len);
    }
    let by_length = (longest / seg.fs).ceil();
    let n = if twist > 0.0 {
        by_length.min((twist / seg.fa).ceil())
    } else {
        by_length
    };
    clamp_count(n).max(1)
}

/// Shares `total` pieces among the edges of a contour in proportion to their
/// lengths, at least one each (fitted to OpenSCAD's output: Webster's method,
/// the next piece goes to the edge with the largest length / (pieces + 1/2)).
/// Edges that tie within 0.1% and cannot all get one take turns evenly
/// around the contour.
fn share_pieces(lengths: &[f64], total: u32) -> Vec<u32> {
    const TIE: f64 = 1.0 - 1e-3;
    let mut counts = vec![1; lengths.len()];
    let mut left = (total as usize).saturating_sub(lengths.len());
    while left > 0 {
        let claim = |e: usize| lengths[e] / (f64::from(counts[e]) + 0.5);
        let largest = (0..lengths.len()).map(claim).fold(0.0, f64::max);
        if largest <= 0.0 {
            break;
        }
        let tied: Vec<usize> = (0..lengths.len())
            .filter(|&e| claim(e) >= largest * TIE)
            .collect();
        let given = left.min(tied.len());
        for k in 0..given {
            counts[tied[k * tied.len() / given]] += 1;
        }
        left -= given;
    }
    counts
}

/// Subdivision count of every edge of every contour (1: none). Each contour
/// gets `segments` pieces if given; else, on curved walls, `$fn` pieces, or
/// pieces up to `$fs` long but no more than `360 / $fa`. What counts is the
/// longest of an edge's bottom and top copies.
fn edge_counts(region: &Planar, p: &LinearParams, scale: DVec2) -> Vec<Vec<u32>> {
    let seg = &p.tessellation;
    let curved = is_curved(p);
    region
        .contours
        .iter()
        .map(|c| {
            let lengths: Vec<f64> = (0..c.len())
                .map(|k| {
                    let d = c[(k + 1) % c.len()] - c[k];
                    d.length().max((d * scale).length())
                })
                .collect();
            let total = match p.segments {
                Some(n) => n,
                None if !curved => 0.0,
                None if seg.fn_ > 0.0 => seg.fn_.max(3.0),
                None => {
                    let most = (360.0 / seg.fa).ceil().max(3.0);
                    let by_length = lengths.iter().map(|len| (len / seg.fs).ceil().max(1.0));
                    if by_length.clone().sum::<f64>() <= most {
                        return by_length.map(clamp_count).collect();
                    }
                    most
                }
            };
            share_pieces(&lengths, clamp_count(total))
        })
        .collect()
}

/// Inserts the edge subdivision points (`a * (1 - t) + b * t`), before
/// the slice transforms are applied.
fn subdivide(contour: &[DVec2], counts: &[u32]) -> Vec<DVec2> {
    let mut out = Vec::with_capacity(counts.iter().sum::<u32>() as usize);
    for (k, &a) in contour.iter().enumerate() {
        let b = contour[(k + 1) % contour.len()];
        out.push(a);
        let n = counts[k];
        for j in 1..n {
            let t = f64::from(j) / f64::from(n);
            out.push(a * (1.0 - t) + b * t);
        }
    }
    out
}

/// Unit direction of a linear extrusion; +Z when missing or not upwards.
pub fn linear_direction(direction: Option<DVec3>) -> DVec3 {
    match direction {
        // Already unit length (normalizing again would move it by an ulp).
        Some(v) if v.z > 0.0 && v.is_finite() => v,
        _ => DVec3::Z,
    }
}

pub fn linear_extrude(region: &Planar, p: &LinearParams) -> Option<PolySet> {
    if !(p.height > 0.0 && p.height.is_finite()) || region.is_empty() {
        return None;
    }
    let scale = DVec2::new(p.scale.x.max(0.0), p.scale.y.max(0.0));
    let slices = match p.slices {
        Some(s) => clamp_count(s).max(1),
        None => default_slices(region, p, scale),
    };
    // Curved walls also get their profile edges subdivided.
    let counts = edge_counts(region, p, scale);
    let flat = Planar::new(
        region
            .contours
            .iter()
            .zip(&counts)
            .map(|(c, n)| subdivide(c, n))
            .collect(),
    );
    // The extrusion runs `height` along the (unit) direction.
    let dir = linear_direction(p.direction);
    let base = if p.center {
        -dir * (p.height / 2.0)
    } else {
        DVec3::ZERO
    };

    let mut b = Builder::new();
    // Vertex ids per slice, contour, point.
    let mut rings: Vec<Vec<Vec<u32>>> = Vec::with_capacity(slices as usize + 1);
    for i in 0..=slices {
        let along = p.height * f64::from(i) / f64::from(slices);
        let shift = if dir == DVec3::Z {
            DVec3::new(0.0, 0.0, along + base.z)
        } else {
            dir * along + base
        };
        let slice = flat
            .contours
            .iter()
            .map(|contour| {
                contour
                    .iter()
                    .map(|&q| {
                        let r = slice_point(q, p, scale, f64::from(i), f64::from(slices));
                        b.vertex(DVec3::new(r.x + shift.x, r.y + shift.y, shift.z))
                    })
                    .collect::<Vec<u32>>()
            })
            .collect();
        rings.push(slice);
    }
    // Sides.
    for i in 0..slices as usize {
        for (lo, hi) in rings[i].iter().zip(&rings[i + 1]) {
            let n = lo.len();
            for k in 0..n {
                let k1 = (k + 1) % n;
                if p.twist == 0.0 {
                    // Straight or scaled walls: quads, split by the tessellator.
                    b.face(&[lo[k], lo[k1], hi[k1], hi[k]]);
                    continue;
                }
                // Twisted quads are not planar: OpenSCAD splits them along the
                // shorter diagonal (on ties: the lower one for a positive twist).
                let v = |i: u32| b.ps.vertices[i as usize];
                let d_low = v(lo[k]).distance_squared(v(hi[k1]));
                let d_high = v(lo[k1]).distance_squared(v(hi[k]));
                let tie = (d_low - d_high).abs() <= 1e-9 * (d_low + d_high);
                let low = if tie { p.twist >= 0.0 } else { d_low < d_high };
                if low {
                    b.face(&[lo[k], lo[k1], hi[k1]]);
                    b.face(&[lo[k], hi[k1], hi[k]]);
                } else {
                    b.face(&[lo[k], lo[k1], hi[k]]);
                    b.face(&[lo[k1], hi[k1], hi[k]]);
                }
            }
        }
    }
    // Caps.
    let tris = flat.triangulate();
    for (ring, flip) in [(&rings[0], true), (&rings[slices as usize], false)] {
        let ids: Vec<u32> = ring.iter().flatten().copied().collect();
        for t in &tris {
            let f = [ids[t[0]], ids[t[1]], ids[t[2]]];
            if flip {
                b.face(&[f[0], f[2], f[1]]);
            } else {
                b.face(&f);
            }
        }
    }
    Some(b.finish())
}

pub struct RotateParams {
    pub angle: f64,
    pub start: f64,
    pub tessellation: Segments,
}

/// Errors reported by OpenSCAD for `rotate_extrude`.
pub enum RotateError {
    CrossesAxis { min_x: f64, max_x: f64 },
}

impl RotateError {
    pub fn message(&self) -> String {
        match self {
            Self::CrossesAxis { min_x, max_x } => format!(
                "Children of rotate_extrude() may not lie across the Y axis (Range of X coords for all children [{min_x:.2} : {max_x:.2}])"
            ),
        }
    }
}

pub fn rotate_extrude(region: &Planar, p: &RotateParams) -> Result<Option<PolySet>, RotateError> {
    if region.is_empty() || p.angle == 0.0 || !p.angle.is_finite() {
        return Ok(None);
    }
    let (min, max) = region.bounds();
    if min.x < 0.0 && max.x > 0.0 {
        return Err(RotateError::CrossesAxis {
            min_x: min.x,
            max_x: max.x,
        });
    }
    // Profiles at x <= 0 keep their negative X coordinates so partial
    // revolutions sweep on the `-X` side (`(-r, 0)` at angle 0), like OpenSCAD.
    let max_x = min.x.abs().max(max.x.abs());
    let angle = p.angle.clamp(-360.0, 360.0);
    let full = angle.abs() >= 360.0;
    let n = fragments(max_x, &p.tessellation);
    let steps = clamp_count((f64::from(n) * angle.abs() / 360.0).ceil()).max(1);
    let start = p.start;

    let mut b = Builder::new();
    let ring_count = if full { steps } else { steps + 1 };
    let mut rings: Vec<Vec<Vec<u32>>> = Vec::with_capacity(ring_count as usize);
    for j in 0..ring_count {
        let a = start + angle * f64::from(j) / f64::from(steps);
        let (c, s) = (cos_degrees(a), sin_degrees(a));
        rings.push(
            region
                .contours
                .iter()
                .map(|contour| {
                    contour
                        .iter()
                        .map(|q| b.vertex(DVec3::new(q.x * c, q.x * s, q.y)))
                        .collect()
                })
                .collect(),
        );
    }
    for j in 0..steps as usize {
        let next = (j + 1) % ring_count as usize;
        for (cur, nxt) in rings[j].iter().zip(&rings[next]) {
            let len = cur.len();
            for k in 0..len {
                let k1 = (k + 1) % len;
                b.face(&[cur[k], nxt[k], nxt[k1], cur[k1]]);
            }
        }
    }
    if !full {
        let tris = region.triangulate();
        let first: Vec<u32> = rings[0].iter().flatten().copied().collect();
        let last: Vec<u32> = rings[steps as usize].iter().flatten().copied().collect();
        for t in &tris {
            b.face(&[first[t[0]], first[t[1]], first[t[2]]]);
            b.face(&[last[t[0]], last[t[2]], last[t[1]]]);
        }
    }
    Ok(Some(b.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Planar {
        Planar::new(vec![vec![
            DVec2::new(x0, y0),
            DVec2::new(x1, y0),
            DVec2::new(x1, y1),
            DVec2::new(x0, y1),
        ]])
    }

    fn fn_(n: f64) -> Segments {
        Segments {
            fn_: n,
            ..Segments::default()
        }
    }

    fn linear(height: f64) -> LinearParams {
        LinearParams {
            height,
            direction: None,
            center: false,
            twist: 0.0,
            slices: None,
            segments: None,
            scale: DVec2::ONE,
            tessellation: Segments::default(),
        }
    }

    #[test]
    fn prism_and_pyramid() {
        let sq = square(0.0, 0.0, 2.0, 3.0);
        let prism = linear_extrude(&sq, &linear(4.0)).unwrap();
        assert_eq!(prism.vertices.len(), 8);
        let m = prism.to_manifold().unwrap();
        assert!((m.volume() - 24.0).abs() < 1e-9);
        let pyramid = linear_extrude(
            &sq,
            &LinearParams {
                scale: DVec2::ZERO,
                center: true,
                ..linear(3.0)
            },
        )
        .unwrap();
        assert_eq!(pyramid.vertices.len(), 5);
        let m = pyramid.to_manifold().unwrap();
        assert!((m.volume() - 6.0).abs() < 1e-9);
        assert_eq!(m.bounds().min.z, -1.5);
    }

    #[test]
    fn pieces_are_shared_like_openscad() {
        // Counts read from OpenSCAD's output.
        assert_eq!(share_pieces(&[10.0, 8.0, 10.0, 8.0], 17), [5, 4, 4, 4]);
        assert_eq!(share_pieces(&[10.0, 4.0, 10.0, 4.0], 11), [4, 2, 4, 1]);
        assert_eq!(share_pieces(&[3.827; 8], 11), [2, 1, 2, 1, 1, 2, 1, 1]);
        assert_eq!(share_pieces(&[7.654; 8], 30), [4, 4, 4, 3, 4, 4, 4, 3]);
        // Different edges with the same claim take turns too.
        let lengths = [2.0, 1.0, 1.0, 2.0, 3.0, 1.0];
        assert_eq!(share_pieces(&lengths, 15), [3, 2, 1, 3, 5, 1]);
        // Never fewer than one each.
        assert_eq!(share_pieces(&[5.0, 1.0, 5.0], 2), [1, 1, 1]);
        assert_eq!(share_pieces(&[0.0, 0.0], 9), [1, 1]);
        assert_eq!(share_pieces(&[], 9), []);
    }

    #[test]
    fn twisted_slices() {
        let sq = square(-1.0, -1.0, 1.0, 1.0);
        let twisted = linear_extrude(
            &sq,
            &LinearParams {
                twist: 90.0,
                ..linear(1.0)
            },
        )
        .unwrap();
        let m = twisted.to_manifold().unwrap();
        assert_eq!(m.status(), Ok(()));
        // Clockwise: the corner (1, -1) ends at (-1, -1).
        assert!(twisted.vertices.contains(&DVec3::new(-1.0, -1.0, 1.0)));
    }

    #[test]
    fn revolutions() {
        let sq = square(5.0, 0.0, 6.0, 1.0);
        let ring = rotate_extrude(
            &sq,
            &RotateParams {
                angle: 360.0,
                start: 180.0,
                tessellation: fn_(8.0),
            },
        )
        .ok()
        .flatten()
        .unwrap();
        assert_eq!(ring.vertices.len(), 32);
        let m = ring.to_manifold().unwrap();
        assert_eq!(m.genus(), 1);
        let quarter = rotate_extrude(
            &sq,
            &RotateParams {
                angle: 90.0,
                start: 0.0,
                tessellation: fn_(8.0),
            },
        )
        .ok()
        .flatten()
        .unwrap();
        assert_eq!(quarter.vertices.len(), 12);
        assert!(quarter.to_manifold().unwrap().volume() > 0.0);
        // Touching the axis: points there are shared.
        let disc = rotate_extrude(
            &square(0.0, 0.0, 1.0, 1.0),
            &RotateParams {
                angle: 360.0,
                start: 180.0,
                tessellation: fn_(8.0),
            },
        )
        .ok()
        .flatten()
        .unwrap();
        assert_eq!(disc.vertices.len(), 18);
        assert_eq!(disc.to_manifold().unwrap().status(), Ok(()));
        let across = rotate_extrude(
            &square(-1.0, 0.0, 1.0, 1.0),
            &RotateParams {
                angle: 360.0,
                start: 0.0,
                tessellation: fn_(8.0),
            },
        );
        assert_eq!(
            across.err().map(|e| e.message()).unwrap(),
            "Children of rotate_extrude() may not lie across the Y axis (Range of X coords for all children [-1.00 : 1.00])"
        );
    }
}
