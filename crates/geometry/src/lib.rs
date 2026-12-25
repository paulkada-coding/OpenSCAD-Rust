//! Core geometry types shared by the evaluator, the exporters and the renderer.
//!
//! Coordinates are `f64` end to end (like OpenSCAD and Manifold); conversion to
//! `f32` happens only at the GPU boundary.

use std::collections::HashMap;

pub mod csg;
mod csg_text;
mod format;
pub mod instance;
pub mod pick;
pub mod topology;
mod trig;

pub use csg_text::to_csg_text;

pub use format::{format_number, format_number_csg};
pub use glam;
use glam::DVec3;
pub use trig::{cos_degrees, sin_degrees};

/// Axis-aligned bounding box. An empty box has `min > max`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: DVec3,
    pub max: DVec3,
}

impl Aabb {
    pub const EMPTY: Self = Self {
        min: DVec3::splat(f64::INFINITY),
        max: DVec3::splat(f64::NEG_INFINITY),
    };

    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y || self.min.z > self.max.z
    }

    pub fn include(&mut self, p: DVec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    pub fn size(&self) -> DVec3 {
        if self.is_empty() {
            DVec3::ZERO
        } else {
            self.max - self.min
        }
    }

    pub fn center(&self) -> DVec3 {
        (self.min + self.max) * 0.5
    }

    /// Whether the ray `origin + t * direction` (`t >= 0`) meets the box
    /// (slab test).
    pub fn hit_by_ray(&self, origin: DVec3, direction: DVec3) -> bool {
        self.ray_entry(origin, direction).is_some()
    }

    /// The parameter `t >= 0` where a ray enters the box (0 when it starts
    /// inside), or `None` when it misses it.
    pub(crate) fn ray_entry(&self, origin: DVec3, direction: DVec3) -> Option<f64> {
        if self.is_empty() {
            return None;
        }
        let (mut near, mut far) = (0.0f64, f64::INFINITY);
        for axis in 0..3 {
            let (o, d) = (origin[axis], direction[axis]);
            let (lo, hi) = (self.min[axis], self.max[axis]);
            if d == 0.0 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (t0, t1) = ((lo - o) / d, (hi - o) / d);
            near = near.max(t0.min(t1));
            far = far.min(t0.max(t1));
            if near > far {
                return None;
            }
        }
        Some(near)
    }
}

impl Default for Aabb {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Indexed triangle mesh. Triangles are wound counter-clockwise when seen
/// from outside the solid (the STL / OpenSCAD convention).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
}

impl Mesh {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds an indexed mesh from unconnected triangles, merging vertices
    /// with bit-identical coordinates (as found in STL files).
    pub fn from_triangle_soup(soup: impl IntoIterator<Item = [DVec3; 3]>) -> Self {
        let mut mesh = Self::new();
        let mut index: HashMap<[u64; 3], u32> = HashMap::new();
        for tri in soup {
            let ids = tri.map(|p| {
                // Treat -0.0 and 0.0 as the same point.
                let p = p + DVec3::ZERO;
                let key = [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
                *index.entry(key).or_insert_with(|| {
                    mesh.vertices.push(p);
                    (mesh.vertices.len() - 1) as u32
                })
            });
            // Skip triangles that collapsed to a line or a point.
            if ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2] {
                mesh.triangles.push(ids);
            }
        }
        mesh
    }

    /// Builds a mesh from flat arrays, as other programs (or JavaScript)
    /// hand them over: x, y, z of each vertex, then three vertex indices per
    /// triangle. Malformed input is rejected with an explanation.
    pub fn from_flat(vertices: &[f64], triangles: &[u32]) -> Result<Self, String> {
        if !vertices.len().is_multiple_of(3) {
            return Err(format!(
                "vertices must hold 3 coordinates per vertex, got {} numbers",
                vertices.len()
            ));
        }
        if !triangles.len().is_multiple_of(3) {
            return Err(format!(
                "triangles must hold 3 indices per triangle, got {} numbers",
                triangles.len()
            ));
        }
        if let Some(bad) = vertices.iter().find(|v| !v.is_finite()) {
            return Err(format!("vertex coordinate {bad} is not a finite number"));
        }
        let count = vertices.len() / 3;
        if let Some(bad) = triangles.iter().find(|&&i| i as usize >= count) {
            return Err(format!(
                "vertex index {bad} out of range ({count} vertices)"
            ));
        }
        Ok(Self {
            vertices: vertices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&c| DVec3::from_array(c))
                .collect(),
            triangles: triangles.as_chunks::<3>().0.to_vec(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    pub fn triangle(&self, i: usize) -> [DVec3; 3] {
        self.triangles[i].map(|v| self.vertices[v as usize])
    }

    pub fn triangles(&self) -> impl ExactSizeIterator<Item = [DVec3; 3]> + '_ {
        self.triangles
            .iter()
            .map(|t| t.map(|v| self.vertices[v as usize]))
    }

    /// Unit normal of triangle `i`, or zero for a degenerate triangle.
    pub fn face_normal(&self, i: usize) -> DVec3 {
        let [a, b, c] = self.triangle(i);
        (b - a).cross(c - a).normalize_or_zero()
    }

    /// Bounds of the vertices actually referenced by triangles.
    pub fn bounds(&self) -> Aabb {
        let mut aabb = Aabb::EMPTY;
        for t in &self.triangles {
            for &v in t {
                aabb.include(self.vertices[v as usize]);
            }
        }
        aabb
    }

    /// Enclosed volume (divergence theorem). Positive for a closed mesh with
    /// outward-facing triangles; meaningless for open meshes.
    pub fn volume(&self) -> f64 {
        self.triangles()
            .map(|[a, b, c]| a.dot(b.cross(c)))
            .sum::<f64>()
            / 6.0
    }

    pub fn surface_area(&self) -> f64 {
        self.triangles()
            .map(|[a, b, c]| (b - a).cross(c - a).length() * 0.5)
            .sum()
    }

    /// Edges worth drawing as outlines: creases sharper than `min_angle_deg`,
    /// plus open (one face) and non-manifold (3+ faces) edges.
    ///
    /// Where two surfaces nearly coincide, boolean operations leave needles:
    /// triangles as thin as the rounding errors, which look in any direction.
    /// They are not creases: what counts is the face on their other side.
    pub fn feature_edges(&self, min_angle_deg: f64) -> Vec<[u32; 2]> {
        let mut faces_by_edge: HashMap<[u32; 2], Vec<usize>> = HashMap::new();
        for (face, tri) in self.triangles.iter().enumerate() {
            for edge in edges_of(tri) {
                faces_by_edge.entry(edge).or_default().push(face);
            }
        }
        let thin = NEEDLE * self.bounds().size().length();
        let normals: Vec<Option<DVec3>> = (0..self.triangles.len())
            .map(|face| {
                let [a, b, c] = self.triangle(face);
                let (u, v) = (b - a, c - a);
                let longest = u.length().max(v.length()).max(u.distance(v));
                (u.cross(v).length() > thin * longest).then(|| self.face_normal(face))
            })
            .collect();
        let cos_limit = min_angle_deg.to_radians().cos();
        let mut edges: Vec<[u32; 2]> = faces_by_edge
            .iter()
            .filter(|(edge, faces)| {
                let &[f, g] = faces.as_slice() else {
                    return true;
                };
                let ends = edge.map(|v| self.vertices[v as usize]);
                let (normal, other) = match (normals[f], normals[g]) {
                    (Some(a), Some(b)) => return a.dot(b) < cos_limit,
                    (Some(a), None) => (a, g),
                    (None, Some(b)) => (b, f),
                    // Inside a needle, or between two.
                    (None, None) => return false,
                };
                ends[0].distance(ends[1]) > thin
                    && match self.beyond_needles(other, **edge, &faces_by_edge, &normals) {
                        Beyond::Face(across) => normal.dot(across) < cos_limit,
                        Beyond::Border => true,
                        Beyond::Unknown => false,
                    }
            })
            .map(|(edge, _)| *edge)
            .collect();
        edges.sort_unstable();
        edges
    }

    /// What is on the other side of the needle `face`, entered through `edge`:
    /// at the middle of that edge, needles have nearly no width.
    fn beyond_needles(
        &self,
        mut face: usize,
        mut edge: [u32; 2],
        faces_by_edge: &HashMap<[u32; 2], Vec<usize>>,
        normals: &[Option<DVec3>],
    ) -> Beyond {
        /// More needles side by side are not followed.
        const MOST: usize = 32;
        let point = |v: u32| self.vertices[v as usize];
        let middle = (point(edge[0]) + point(edge[1])) / 2.0;
        for _ in 0..MOST {
            let distance = |[a, b]: [u32; 2]| {
                let (a, along) = (point(a), point(b) - point(a));
                let t = (middle - a).dot(along) / along.length_squared();
                // Not a number when the ends are the same.
                let t = if t.is_finite() {
                    t.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                middle.distance(a + along * t)
            };
            let next = edges_of(&self.triangles[face])
                .into_iter()
                .filter(|e| *e != edge)
                .min_by(|a, b| distance(*a).total_cmp(&distance(*b)));
            let Some(next) = next else {
                return Beyond::Unknown;
            };
            edge = next;
            face = match faces_by_edge[&edge].as_slice() {
                [f, g] if *f == face => *g,
                [f, _] => *f,
                _ => return Beyond::Border,
            };
            if let Some(normal) = normals[face] {
                return Beyond::Face(normal);
            }
        }
        Beyond::Unknown
    }

    /// The triangle hit first by the ray `origin + t * direction` (`t > 0`),
    /// seen from either side: back faces are visible in the viewer, so they
    /// can be picked too. `direction` need not be normalized; the hit's
    /// `t` is in units of its length.
    pub fn raycast(&self, origin: DVec3, direction: DVec3) -> Option<RayHit> {
        if direction == DVec3::ZERO || !self.bounds().hit_by_ray(origin, direction) {
            return None;
        }
        let mut best: Option<RayHit> = None;
        for (triangle, [a, b, c]) in self.triangles().enumerate() {
            if let Some(t) = ray_triangle(origin, direction, a, b, c)
                && best.is_none_or(|hit| t < hit.t)
            {
                best = Some(RayHit { triangle, t });
            }
        }
        best
    }
}

/// Triangles thinner than this part of the size of the mesh are needles.
const NEEDLE: f64 = 1e-7;

/// What a needle separates a face from.
enum Beyond {
    /// A face with this normal.
    Face(DVec3),
    /// An open or non-manifold edge.
    Border,
    Unknown,
}

/// The sides of a triangle, each with its lower vertex first.
fn edges_of(triangle: &[u32; 3]) -> [[u32; 2]; 3] {
    let [a, b, c] = *triangle;
    [[a, b], [b, c], [c, a]].map(|[a, b]| [a.min(b), a.max(b)])
}

/// Where a ray meets a mesh: see [`Mesh::raycast`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    /// Index of the triangle that was hit.
    pub triangle: usize,
    /// Ray parameter of the hit point (`origin + t * direction`).
    pub t: f64,
}

/// Möller–Trumbore ray/triangle intersection, two-sided. Returns the ray
/// parameter of the hit, or `None` for a miss, a hit behind the origin or
/// a ray parallel to the triangle.
fn ray_triangle(origin: DVec3, dir: DVec3, a: DVec3, b: DVec3, c: DVec3) -> Option<f64> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    // Relative threshold, so tiny and huge models behave alike.
    if det.abs() <= f64::EPSILON * e1.length() * e2.length() * dir.length() {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unit cube from 12 outward-facing triangles, as an STL would store it.
    fn cube_soup() -> Vec<[DVec3; 3]> {
        let p = |x: f64, y: f64, z: f64| DVec3::new(x, y, z);
        let quads = [
            [p(0., 0., 0.), p(0., 1., 0.), p(1., 1., 0.), p(1., 0., 0.)], // bottom (-z)
            [p(0., 0., 1.), p(1., 0., 1.), p(1., 1., 1.), p(0., 1., 1.)], // top (+z)
            [p(0., 0., 0.), p(1., 0., 0.), p(1., 0., 1.), p(0., 0., 1.)], // front (-y)
            [p(0., 1., 0.), p(0., 1., 1.), p(1., 1., 1.), p(1., 1., 0.)], // back (+y)
            [p(0., 0., 0.), p(0., 0., 1.), p(0., 1., 1.), p(0., 1., 0.)], // left (-x)
            [p(1., 0., 0.), p(1., 1., 0.), p(1., 1., 1.), p(1., 0., 1.)], // right (+x)
        ];
        quads
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .collect()
    }

    #[test]
    fn soup_is_welded() {
        let mesh = Mesh::from_triangle_soup(cube_soup());
        assert_eq!(mesh.vertices.len(), 8);
        assert_eq!(mesh.triangle_count(), 12);
    }

    #[test]
    fn cube_measures() {
        let mesh = Mesh::from_triangle_soup(cube_soup());
        assert!((mesh.volume() - 1.0).abs() < 1e-12);
        assert!((mesh.surface_area() - 6.0).abs() < 1e-12);
        let b = mesh.bounds();
        assert_eq!(b.min, DVec3::ZERO);
        assert_eq!(b.max, DVec3::ONE);
        assert_eq!(mesh.face_normal(0), DVec3::NEG_Z);
    }

    #[test]
    fn needles_are_not_creases() {
        // Two squares side by side, with a needle between them: `lift` is how
        // much the second one is turned up at its far side.
        let strip = |lift: f64| Mesh {
            vertices: vec![
                DVec3::new(0.0, 0.0, 0.0),
                DVec3::new(10.0, 0.0, 0.0),
                DVec3::new(10.0, 10.0, 0.0),
                DVec3::new(0.0, 10.0, 0.0),
                // Above the shared side by a rounding error.
                DVec3::new(10.0, 4.0, 1e-9),
                DVec3::new(20.0, 0.0, lift),
                DVec3::new(20.0, 10.0, lift),
            ],
            triangles: vec![
                [0, 1, 2],
                [0, 2, 3],
                [1, 4, 2],
                [1, 5, 4],
                [4, 5, 6],
                [4, 6, 2],
            ],
        };
        let along_needle = |mesh: &Mesh| {
            mesh.feature_edges(25.0)
                .into_iter()
                .filter(|e| e.iter().all(|v| [1, 2, 4].contains(v)))
                .count()
        };
        assert!(strip(0.0).face_normal(2).z.abs() < 1e-6);
        assert_eq!(along_needle(&strip(0.0)), 0);
        // A real crease is still there, from both sides of the needle.
        assert_eq!(along_needle(&strip(10.0)), 3);
    }

    #[test]
    fn cube_has_twelve_feature_edges() {
        let mesh = Mesh::from_triangle_soup(cube_soup());
        // The face diagonals are flat and must not be reported.
        assert_eq!(mesh.feature_edges(20.0).len(), 12);
    }

    #[test]
    fn open_edges_are_features() {
        let mesh = Mesh::from_triangle_soup([[DVec3::ZERO, DVec3::X, DVec3::Y]]);
        assert_eq!(mesh.feature_edges(20.0).len(), 3);
    }

    #[test]
    fn degenerate_triangles_are_dropped() {
        let a = DVec3::ZERO;
        let b = DVec3::X;
        let mesh = Mesh::from_triangle_soup([[a, b, b], [a, -a, b]]);
        assert!(mesh.is_empty());
    }

    #[test]
    fn empty_bounds() {
        assert!(Mesh::new().bounds().is_empty());
        assert_eq!(Aabb::EMPTY.size(), DVec3::ZERO);
    }

    #[test]
    fn raycast_finds_nearest_face() {
        let mesh = Mesh::from_triangle_soup(cube_soup());
        // From above, straight down through the top face.
        let hit = mesh
            .raycast(DVec3::new(0.3, 0.6, 5.0), DVec3::new(0.0, 0.0, -2.0))
            .expect("hit");
        assert!((hit.t - 2.0).abs() < 1e-12, "{hit:?}");
        assert_eq!(mesh.face_normal(hit.triangle), DVec3::Z);
        // From the side, along +x: the left face (-x) comes first.
        let hit = mesh
            .raycast(DVec3::new(-3.0, 0.5, 0.25), DVec3::X)
            .expect("hit");
        assert_eq!(mesh.face_normal(hit.triangle), -DVec3::X);
        assert!((hit.t - 3.0).abs() < 1e-12);
    }

    #[test]
    fn raycast_sees_back_faces_and_ignores_what_is_behind() {
        let mesh = Mesh::from_triangle_soup(cube_soup());
        // From inside, the first face ahead is a back face.
        let hit = mesh.raycast(DVec3::splat(0.5), DVec3::Z).expect("hit");
        assert_eq!(mesh.face_normal(hit.triangle), DVec3::Z);
        assert!((hit.t - 0.5).abs() < 1e-12);
        // Pointing away, beside, or with no direction: no hit.
        assert!(mesh.raycast(DVec3::new(0.5, 0.5, 2.0), DVec3::Z).is_none());
        assert!(mesh.raycast(DVec3::new(2.0, 2.0, 5.0), -DVec3::Z).is_none());
        assert!(mesh.raycast(DVec3::splat(5.0), DVec3::ZERO).is_none());
        assert!(Mesh::new().raycast(DVec3::ZERO, DVec3::X).is_none());
    }

    #[test]
    fn ray_box_slab_test() {
        let aabb = Aabb {
            min: DVec3::ZERO,
            max: DVec3::new(1.0, 1.0, 0.0), // flat, like a 2D result
        };
        assert!(aabb.hit_by_ray(DVec3::new(0.5, 0.5, 1.0), -DVec3::Z));
        assert!(!aabb.hit_by_ray(DVec3::new(0.5, 0.5, 1.0), DVec3::Z));
        assert!(!aabb.hit_by_ray(DVec3::new(2.0, 0.5, 1.0), -DVec3::Z));
        assert!(!Aabb::EMPTY.hit_by_ray(DVec3::ZERO, DVec3::X));
    }

    #[test]
    fn mesh_from_flat_arrays() {
        let mesh = Mesh::from_flat(&[0., 0., 0., 1., 0., 0., 0., 1., 0.], &[0, 1, 2]).unwrap();
        assert_eq!(mesh.triangle_count(), 1);
        assert_eq!(mesh.vertices[1], DVec3::X);
        assert_eq!(mesh.face_normal(0), DVec3::Z);
        assert!(Mesh::from_flat(&[0., 0.], &[]).is_err());
        assert!(Mesh::from_flat(&[0., 0., 0.], &[0, 0]).is_err());
        assert!(Mesh::from_flat(&[0., 0., 0.], &[0, 0, 1]).is_err());
        assert!(Mesh::from_flat(&[0., f64::NAN, 0.], &[]).is_err());
        assert!(Mesh::from_flat(&[], &[]).unwrap().is_empty());
    }
}
