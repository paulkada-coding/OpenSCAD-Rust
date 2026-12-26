//! Faces and edges as a person sees them, recovered from a triangle mesh:
//! a cylinder has three faces and two circular edges, whatever the number of
//! its triangles.
//!
//! 1. Coplanar neighbors are joined into **facets** (`join_coplanar`).
//! 2. Facets inscribed in the same cylinder are joined (`Curved`). A flat
//!    face that continues smoothly into a rounding is not inscribed in the
//!    rounding's circle (it sticks out of it), so it stays apart, however
//!    small the angle between them is.
//! 3. The other smoothly connected facets of similar size (spheres, cones,
//!    twisted and freeform surfaces) form one face of kind
//!    [`FaceKind::Other`]; facets much larger than what surrounds them are
//!    flat faces.
//! 4. The borders of the faces are chained into **edges** and recognized as
//!    lines and circles (`Outlines`).

use std::collections::VecDeque;

use glam::{DVec2, DVec3};

use crate::Mesh;
use crate::pick::model_scale;

/// Neighboring facets that meet at a sharper angle are always separate faces.
/// The viewer outlines the same edges. A cylinder with fewer than 15 sides is
/// therefore a prism with flat sides.
pub const SMOOTH_ANGLE_DEG: f64 = 25.0;

/// Tolerance on positions, as a fraction of the size of the model: a few times
/// the rounding of the 32-bit coordinates of STL files.
const POSITION_TOLERANCE: f64 = 3e-7;
/// Largest angle (radians) between triangles of the same flat face, besides
/// what rounding explains.
const FLAT_ANGLE: f64 = 2e-3;
/// Triangles and arcs thinner than this many position tolerances have no
/// reliable direction.
const THIN: f64 = 4.0;
/// Largest angle (radians) between a cylinder's axis and the lines along it.
const AXIS_ANGLE: f64 = 5e-4;
/// How far from the circle a facet of a cylinder may be while the circle is
/// still approximate, as a fraction of the height of the arc over two
/// neighboring facets. A flat face tangent to the cylinder and as wide as its
/// facets is 1 away. The second value is for a second attempt, when the
/// first one took in a facet that belongs to something else.
const ARC_TOLERANCES: [f64; 2] = [0.25, 0.02];
/// The same once the circle is known.
const FINAL_ARC_TOLERANCE: f64 = 1e-3;
/// Relative difference between the widths of two facets a cylinder can be
/// recognized from.
const SAME_WIDTH: f64 = 0.05;
/// Fewest sides of a cylinder: two flat faces at a small angle are not one.
/// Three sides of similar width are always inscribed in some circle, so they
/// are considered only after the clear cases, and only if the surface does
/// not go on with other sides like them (as an ellipse does).
const MIN_CYLINDER_SIDES: [usize; 2] = [4, 3];
/// Fewest sides of a cylinder recognized from two sides of different width. A
/// rounding rounded again (`offset()` of an `offset()`) alternates two widths.
const MIN_UNEVEN_SIDES: usize = 6;
/// Sides are alike when the ratio of their widths is in this range.
const ALIKE_WIDTHS: std::ops::RangeInclusive<f64> = 0.55..=2.5;
/// When what grows from two facets turns out not to be a cylinder, the search
/// does not start again from the nearest of its facets, one in this many: it
/// would nearly always grow the same way, and every strip of a fine sphere
/// would be followed again from each of its sides. From farther away it can
/// grow differently: with 4 instead of 8, small roundings next to others of
/// slightly different radius are lost.
const RETRY_SPACING: usize = 8;
/// Fewest facets of another curved face.
const MIN_CURVED_FACETS: u32 = 5;
/// A facet this many times wider than its neighbors is a flat face.
const FLAT_WIDTH_RATIO: f64 = 2.5;
/// A cylinder that continues smoothly at both ends into facets at least this
/// long (relative to its own length) is a slice of a larger curved
/// surface: a torus, a sphere, a bent tube.
const SLICE_LENGTH_RATIO: f64 = 0.5;
/// Corner (cosine of 45°) that separates two edges between the same faces.
const EDGE_CORNER_COS: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// Relative tolerance on the radius of circular edges.
const CIRCLE_TOLERANCE: f64 = 2e-4;
/// Triangles examined to estimate the width of large facets.
const WIDTH_SAMPLES: usize = 64;

const NONE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FaceKind {
    /// `origin` is the centroid of the face, `normal` points outward.
    Plane {
        origin: DVec3,
        normal: DVec3,
    },
    /// The side of a cylinder or of a round hole, or a part of it. `axis` is
    /// a unit vector, `origin` a point of the axis near the face.
    Cylinder {
        origin: DVec3,
        axis: DVec3,
        radius: f64,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub kind: FaceKind,
    /// Indices of its triangles in the mesh, ascending.
    pub triangles: Vec<u32>,
    pub area: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EdgeKind {
    Line,
    /// A circle or an arc.
    Circle {
        center: DVec3,
        axis: DVec3,
        radius: f64,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub kind: EdgeKind,
    /// Its points in order. The first is not repeated at the end of a closed
    /// edge.
    pub points: Vec<DVec3>,
    pub closed: bool,
    /// The faces on its two sides; the second is `None` where the mesh is
    /// open. Where more than two triangles meet, two of them are given.
    pub faces: [Option<u32>; 2],
}

impl Edge {
    /// The straight pieces it is made of.
    pub fn segments(&self) -> impl Iterator<Item = [DVec3; 2]> + '_ {
        let closing = match (self.closed, self.points.first(), self.points.last()) {
            (true, Some(&first), Some(&last)) => Some([last, first]),
            _ => None,
        };
        self.points.windows(2).map(|w| [w[0], w[1]]).chain(closing)
    }

    /// Length of the drawn edge (for a circle, of its polygon).
    pub fn length(&self) -> f64 {
        self.segments().map(|[a, b]| a.distance(b)).sum()
    }
}

/// The faces and edges of a mesh. Valid only for the mesh it was built from.
#[derive(Debug, Clone, Default)]
pub struct Topology {
    faces: Vec<Face>,
    edges: Vec<Edge>,
    triangle_faces: Vec<u32>,
}

impl Topology {
    /// `labels` is an optional number per triangle (for instance, the object
    /// it comes from): faces never span two labels. Labels of the wrong
    /// length are ignored.
    pub fn new(mesh: &Mesh, labels: Option<&[u32]>) -> Self {
        let labels = labels.filter(|l| l.len() == mesh.triangle_count());
        let tolerance = POSITION_TOLERANCE * model_scale(&mesh.bounds());
        let mesh_edges = mesh_edges(mesh);
        let facets = join_coplanar(mesh, labels, &mesh_edges, tolerance);
        let (group, cylinders) = Curved::new(mesh, labels, &facets, &mesh_edges, tolerance).join();
        let (faces, triangle_faces) = build_faces(mesh, &facets, &group, &cylinders);
        let edges = Outlines::new(mesh, &facets, &triangle_faces, &mesh_edges, tolerance).edges();
        Self {
            faces,
            edges,
            triangle_faces,
        }
    }

    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// The face a triangle belongs to.
    pub fn face_of(&self, triangle: usize) -> Option<usize> {
        self.triangle_faces.get(triangle).map(|&f| f as usize)
    }

    /// The triangles of a face as a mesh of their own.
    pub fn face_mesh(&self, mesh: &Mesh, face: usize) -> Mesh {
        let triangles = &self.faces[face].triangles;
        Mesh {
            vertices: triangles
                .iter()
                .flat_map(|&t| mesh.triangle(t as usize))
                .collect(),
            triangles: (0..triangles.len() as u32)
                .map(|i| [3 * i, 3 * i + 1, 3 * i + 2])
                .collect(),
        }
    }

    /// Extents of a face: of a flat one, along and across its longest
    /// straight edge; of a cylindrical one, its length along the axis
    /// (twice). `None` for other faces.
    pub fn face_size(&self, mesh: &Mesh, face: usize) -> Option<[f64; 2]> {
        let along = match self.faces[face].kind {
            FaceKind::Plane { normal, .. } => {
                let longest = self
                    .edges
                    .iter()
                    .filter(|e| e.kind == EdgeKind::Line && e.faces.contains(&Some(face as u32)))
                    .max_by(|a, b| a.length().total_cmp(&b.length()));
                let direction = longest
                    .and_then(|e| Some(*e.points.last()? - *e.points.first()?))
                    .map_or(DVec3::ZERO, DVec3::normalize_or_zero);
                let first = if direction == DVec3::ZERO {
                    normal.any_orthonormal_pair().0
                } else {
                    direction
                };
                [first, normal.cross(first)]
            }
            FaceKind::Cylinder { axis, .. } => [axis, axis],
            FaceKind::Other => return None,
        };
        Some(along.map(|direction| {
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            for &t in &self.faces[face].triangles {
                for p in mesh.triangle(t as usize) {
                    let position = p.dot(direction);
                    low = low.min(position);
                    high = high.max(position);
                }
            }
            high - low
        }))
    }
}

// ------------------------------------------------------------------ helpers

/// Items grouped by a small integer key.
struct Groups {
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Groups {
    /// From `(key, item)` pairs with keys below `count`; the order of the
    /// items is kept within a group.
    fn new(count: usize, pairs: impl Iterator<Item = (u32, u32)> + Clone) -> Self {
        let mut starts = vec![0u32; count + 1];
        for (key, _) in pairs.clone() {
            starts[key as usize + 1] += 1;
        }
        for i in 0..count {
            starts[i + 1] += starts[i];
        }
        let mut next = starts.clone();
        let mut items = vec![0u32; starts[count] as usize];
        for (key, item) in pairs {
            let slot = &mut next[key as usize];
            items[*slot as usize] = item;
            *slot += 1;
        }
        Self { starts, items }
    }

    fn get(&self, key: u32) -> &[u32] {
        let key = key as usize;
        &self.items[self.starts[key] as usize..self.starts[key + 1] as usize]
    }
}

/// An edge of the triangle mesh.
struct MeshEdge {
    vertices: [u32; 2],
    /// Triangles on its sides, the second [`NONE`] for an open edge.
    triangles: [u32; 2],
    /// Exactly two triangles meet here.
    regular: bool,
}

fn mesh_edges(mesh: &Mesh) -> Vec<MeshEdge> {
    let mut sides: Vec<(u64, u32)> = Vec::with_capacity(mesh.triangle_count() * 3);
    for (t, tri) in mesh.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if a != b {
                let key = (u64::from(a.min(b)) << 32) | u64::from(a.max(b));
                sides.push((key, t as u32));
            }
        }
    }
    sides.sort_unstable();
    sides
        .chunk_by(|a, b| a.0 == b.0)
        .map(|group| {
            let key = group[0].0;
            MeshEdge {
                vertices: [(key >> 32) as u32, key as u32],
                triangles: [group[0].1, group.get(1).map_or(NONE, |s| s.1)],
                regular: group.len() == 2 && group[0].1 != group[1].1,
            }
        })
        .collect()
}

fn same_label(labels: Option<&[u32]>, a: u32, b: u32) -> bool {
    labels.is_none_or(|l| l[a as usize] == l[b as usize])
}

// ------------------------------------------------------------------- facets

/// Maximal flat pieces of the surface.
struct Facets {
    of_triangle: Vec<u32>,
    /// Zero for degenerate facets.
    normals: Vec<DVec3>,
    /// Area centroids.
    centers: Vec<DVec3>,
    areas: Vec<f64>,
    triangles: Groups,
}

impl Facets {
    fn len(&self) -> usize {
        self.normals.len()
    }
}

/// Grows facets over coplanar neighbors, from the largest triangles, whose
/// planes are the most accurate.
fn join_coplanar(
    mesh: &Mesh,
    labels: Option<&[u32]>,
    edges: &[MeshEdge],
    tolerance: f64,
) -> Facets {
    let count = mesh.triangle_count();
    let mut neighbors = vec![[NONE; 3]; count];
    for edge in edges.iter().filter(|e| e.regular) {
        let [a, b] = edge.triangles;
        for (from, to) in [(a, b), (b, a)] {
            if let Some(slot) = neighbors[from as usize].iter_mut().find(|n| **n == NONE) {
                *slot = to;
            }
        }
    }
    // Normals scaled by the area.
    let vectors: Vec<DVec3> = mesh
        .triangles()
        .map(|[a, b, c]| (b - a).cross(c - a) * 0.5)
        .collect();
    let mut order: Vec<u32> = (0..count as u32).collect();
    order.sort_unstable_by(|&a, &b| {
        vectors[b as usize]
            .length_squared()
            .total_cmp(&vectors[a as usize].length_squared())
            .then(a.cmp(&b))
    });

    let mut of_triangle = vec![NONE; count];
    let (mut normals, mut centers, mut areas) = (Vec::new(), Vec::new(), Vec::new());
    let mut stack = Vec::new();
    for seed in order {
        if of_triangle[seed as usize] != NONE {
            continue;
        }
        let facet = normals.len() as u32;
        of_triangle[seed as usize] = facet;
        let [a, b, c] = mesh.triangle(seed as usize);
        let first_center = (a + b + c) / 3.0;
        let mut vector = vectors[seed as usize];
        let mut area = vector.length();
        let mut moment = first_center * area;
        stack.push(seed);
        while let Some(triangle) = stack.pop() {
            for next in neighbors[triangle as usize] {
                if next == NONE
                    || of_triangle[next as usize] != NONE
                    || !same_label(labels, next, seed)
                {
                    continue;
                }
                let normal = vector.normalize_or_zero();
                if normal == DVec3::ZERO {
                    continue;
                }
                let corners = mesh.triangle(next as usize);
                let added = vectors[next as usize];
                if !is_coplanar(corners, added, moment / area, normal, tolerance) {
                    continue;
                }
                of_triangle[next as usize] = facet;
                let size = added.length();
                vector += added;
                area += size;
                moment += (corners[0] + corners[1] + corners[2]) / 3.0 * size;
                stack.push(next);
            }
        }
        normals.push(vector.normalize_or_zero());
        centers.push(if area > 0.0 {
            moment / area
        } else {
            first_center
        });
        areas.push(area);
    }
    let triangles = Groups::new(
        normals.len(),
        of_triangle
            .iter()
            .enumerate()
            .map(|(t, &facet)| (facet, t as u32)),
    );
    Facets {
        of_triangle,
        normals,
        centers,
        areas,
        triangles,
    }
}

/// Whether a triangle (`vector`: its normal scaled by the area) lies in a
/// plane, facing the same way.
fn is_coplanar(
    [a, b, c]: [DVec3; 3],
    vector: DVec3,
    origin: DVec3,
    normal: DVec3,
    tolerance: f64,
) -> bool {
    let distance = [a, b, c]
        .map(|p| (p - origin).dot(normal).abs())
        .into_iter()
        .fold(0.0, f64::max);
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    let height = if longest > 0.0 {
        2.0 * vector.length() / longest
    } else {
        0.0
    };
    if height <= THIN * tolerance {
        // Too thin to have a direction of its own.
        return distance <= THIN * tolerance;
    }
    let own = vector.normalize_or_zero();
    distance <= tolerance
        && own.dot(normal) > 0.0
        && own.cross(normal).length() <= FLAT_ANGLE + 2.0 * tolerance / height
}

// ---------------------------------------------------------- curved surfaces

/// A mesh edge where two facets meet at a small angle.
struct SmoothLink {
    vertices: [u32; 2],
    facets: [u32; 2],
}

impl SmoothLink {
    fn other(&self, facet: u32) -> u32 {
        if self.facets[0] == facet {
            self.facets[1]
        } else {
            self.facets[0]
        }
    }
}

#[derive(Clone)]
struct Cylinder {
    origin: DVec3,
    /// Unit vector.
    axis: DVec3,
    radius: f64,
    /// 1 when the surface faces away from the axis, -1 for a hole.
    side: f64,
    /// Width of its (whole) sides.
    width: f64,
    /// Height of the arc over two neighboring sides.
    arc: f64,
    /// Allowed sine of the angle between a facet and the axis.
    tilt: f64,
    facets: Vec<u32>,
}

impl Cylinder {
    /// Distance of a point from the axis.
    fn distance(&self, p: DVec3) -> f64 {
        let v = p - self.origin;
        (v - self.axis * v.dot(self.axis)).length()
    }

    /// Distance of its flat sides from the axis.
    fn apothem(&self) -> f64 {
        let half = self.width * 0.5;
        (self.radius * self.radius - half * half).max(0.0).sqrt()
    }
}

/// The part of the mesh where facets continue smoothly into each other.
struct Curved<'a> {
    mesh: &'a Mesh,
    facets: &'a Facets,
    links: Vec<SmoothLink>,
    /// Links around each facet.
    links_of: Groups,
    tolerance: f64,
}

impl<'a> Curved<'a> {
    fn new(
        mesh: &'a Mesh,
        labels: Option<&[u32]>,
        facets: &'a Facets,
        edges: &[MeshEdge],
        tolerance: f64,
    ) -> Self {
        let smooth_cos = SMOOTH_ANGLE_DEG.to_radians().cos();
        let links: Vec<SmoothLink> = edges
            .iter()
            .filter(|e| e.regular && same_label(labels, e.triangles[0], e.triangles[1]))
            .map(|e| SmoothLink {
                vertices: e.vertices,
                facets: e.triangles.map(|t| facets.of_triangle[t as usize]),
            })
            .filter(|link| {
                let [a, b] = link.facets;
                // Degenerate facets (zero normal) never pass.
                a != b && facets.normals[a as usize].dot(facets.normals[b as usize]) > smooth_cos
            })
            .collect();
        let links_of = Groups::new(
            facets.len(),
            links
                .iter()
                .enumerate()
                .flat_map(|(i, link)| link.facets.map(|f| (f, i as u32))),
        );
        Self {
            mesh,
            facets,
            links,
            links_of,
            tolerance,
        }
    }

    /// Assigns every facet to a group (facets of the same group form one
    /// face), and returns the cylinders found, each with its facets.
    fn join(&self) -> (Vec<u32>, Vec<Cylinder>) {
        let cylinders = self.find_cylinders(&mut Search::new(self));
        let count = self.facets.len();
        let mut group: Vec<u32> = (0..count as u32).collect();
        let mut taken = vec![false; count];
        for cylinder in &cylinders {
            for &f in &cylinder.facets {
                group[f as usize] = cylinder.facets[0];
                taken[f as usize] = true;
            }
        }

        // What is left: join facets that are not flat faces.
        let joinable: Vec<bool> = (0..count as u32)
            .map(|f| !taken[f as usize] && !self.is_flat_face(f))
            .collect();
        let mut parent: Vec<u32> = (0..count as u32).collect();
        for link in &self.links {
            let [a, b] = link.facets;
            if joinable[a as usize] && joinable[b as usize] {
                let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                if a != b {
                    parent[a.max(b) as usize] = a.min(b);
                }
            }
        }
        let roots: Vec<u32> = (0..count as u32).map(|f| root(&mut parent, f)).collect();
        let mut sizes = vec![0u32; count];
        for &r in &roots {
            sizes[r as usize] += 1;
        }
        for (f, &r) in roots.iter().enumerate() {
            if sizes[r as usize] >= MIN_CURVED_FACETS {
                group[f] = r;
            }
        }
        (group, cylinders)
    }

    fn vertex(&self, v: u32) -> DVec3 {
        self.mesh.vertices[v as usize]
    }

    /// Corners of the triangles of a facet.
    fn corners(&self, facet: u32) -> impl Iterator<Item = DVec3> + '_ {
        self.facets
            .triangles
            .get(facet)
            .iter()
            .flat_map(move |&t| self.mesh.triangle(t as usize))
    }

    /// How far a facet extends from one of its links, measured across it.
    fn width(&self, facet: u32, link: &SmoothLink) -> f64 {
        let [a, b] = link.vertices.map(|v| self.vertex(v));
        let across = self.facets.normals[facet as usize]
            .cross(b - a)
            .normalize_or_zero();
        let triangles = self.facets.triangles.get(facet);
        // Large facets are only compared roughly: a sample is enough.
        let step = triangles.len().div_ceil(WIDTH_SAMPLES).max(1);
        triangles
            .iter()
            .step_by(step)
            .flat_map(|&t| self.mesh.triangle(t as usize))
            .map(|p| (p - a).dot(across).abs())
            .fold(0.0, f64::max)
    }

    /// Whether most of a facet's smooth neighbors are much smaller.
    fn is_flat_face(&self, facet: u32) -> bool {
        let (mut total, mut wider) = (0.0, 0.0);
        for &i in self.links_of.get(facet) {
            let link = &self.links[i as usize];
            let [a, b] = link.vertices.map(|v| self.vertex(v));
            let length = a.distance(b);
            total += length;
            let neighbor = self.width(link.other(facet), link);
            if self.width(facet, link) > FLAT_WIDTH_RATIO * neighbor {
                wider += length;
            }
        }
        wider > total * 0.5
    }

    fn find_cylinders(&self, search: &mut Search) -> Vec<Cylinder> {
        let count = self.facets.len();
        // Longest links first: the sides of a cylinder before the small facets
        // of a sphere at its end.
        let length = |link: &SmoothLink| {
            let [a, b] = link.vertices.map(|v| self.vertex(v));
            a.distance_squared(b)
        };
        let lengths: Vec<f64> = self.links.iter().map(length).collect();
        let mut order: Vec<u32> = (0..self.links.len() as u32).collect();
        order.sort_unstable_by(|&a, &b| {
            lengths[b as usize]
                .total_cmp(&lengths[a as usize])
                .then(a.cmp(&b))
        });

        // Facets connected by links: a search never leaves the region it starts
        // in, and depends on nothing outside it.
        let mut region: Vec<u32> = (0..count as u32).collect();
        for link in &self.links {
            let [a, b] = link.facets.map(|f| root(&mut region, f));
            region[a.max(b) as usize] = a.min(b);
        }
        // Regions where a cylinder was found.
        let mut changed = vec![false; count];
        let mut owner = vec![NONE; count];
        // Facets of slices of larger curved surfaces.
        let mut sliced = vec![false; count];
        let mut cylinders: Vec<Cylinder> = Vec::new();
        let passes = MIN_CYLINDER_SIDES
            .map(|fewest_sides| (fewest_sides, false))
            .into_iter()
            .chain([(MIN_UNEVEN_SIDES, true)]);
        for (fewest_sides, uneven) in passes {
            if fewest_sides == MIN_CYLINDER_SIDES[1] {
                // Accepting fewer sides makes a difference only where there
                // were too few; the rest would give the same results again,
                // unless some of the facets are now taken.
                for (i, link) in self.links.iter().enumerate() {
                    if search.few_sides[i] || changed[root(&mut region, link.facets[0]) as usize] {
                        search.used[i] = false;
                    }
                }
            } else {
                search.used = vec![false; self.links.len()];
            }
            for &seed in &order {
                if search.used[seed as usize] {
                    continue;
                }
                let Some(cylinder) = self.grow(seed, fewest_sides, uneven, &owner, search) else {
                    continue;
                };
                if self.is_slice(&cylinder, |f| search.contains(f)) {
                    for &f in &cylinder.facets {
                        sliced[f as usize] = true;
                    }
                    continue;
                }
                for &f in &cylinder.facets {
                    owner[f as usize] = cylinders.len() as u32;
                }
                changed[root(&mut region, cylinder.facets[0]) as usize] = true;
                cylinders.push(cylinder);
            }
        }

        // The last slice of a bent tube continues smoothly at one end only:
        // drop cylinders that continue into a slice, until none is left.
        let mut kept = vec![true; cylinders.len()];
        loop {
            let mut changed = false;
            for (i, cylinder) in cylinders.iter().enumerate() {
                if kept[i] && self.continues_into(cylinder, |f| sliced[f as usize]) {
                    kept[i] = false;
                    changed = true;
                    for &f in &cylinder.facets {
                        sliced[f as usize] = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        cylinders
            .into_iter()
            .zip(kept)
            .filter_map(|(cylinder, kept)| kept.then_some(cylinder))
            .collect()
    }

    /// Grows a cylinder from two facets of the same width (or, if `uneven`,
    /// of different ones), over all the facets inscribed in the same circle.
    fn grow(
        &self,
        seed: u32,
        fewest_sides: usize,
        uneven: bool,
        owner: &[u32],
        search: &mut Search,
    ) -> Option<Cylinder> {
        search.used[seed as usize] = true;
        let start = self.start(seed, uneven, owner)?;
        // The facets of the last attempt, and how many of them, the nearest to
        // the seed, not to start from again.
        let mut failed: Option<(Cylinder, usize)> = None;
        for (i, &tolerance) in ARC_TOLERANCES.iter().enumerate() {
            let Some((cylinder, exact)) = self.extend(start.clone(), tolerance, owner, search)
            else {
                continue;
            };
            let mut few = false;
            if exact {
                let sides = self.count_sides(&cylinder);
                few = sides < MIN_CYLINDER_SIDES[0];
                if sides >= fewest_sides
                    && (i == 0 && sides >= MIN_CYLINDER_SIDES[0]
                        || self.is_isolated(&cylinder, owner, search))
                {
                    self.skip(&cylinder, cylinder.facets.len(), search);
                    return Some(cylinder);
                }
            }
            search.few_sides[seed as usize] |= few;
            let near = cylinder.facets.len() / RETRY_SPACING;
            let near = failed.map_or(near, |(_, other)| near.min(other));
            failed = Some((cylinder, near));
        }
        if let Some((cylinder, near)) = failed {
            self.skip(&cylinder, near, search);
        }
        None
    }

    /// Starts no other search from the lines along the first `count` facets of
    /// a cylinder, those nearest to where it was grown from.
    fn skip(&self, cylinder: &Cylinder, count: usize, search: &mut Search) {
        for &facet in &cylinder.facets[..count] {
            for &i in self.links_of.get(facet) {
                if search.contains(self.links[i as usize].other(facet)) && self.is_side(cylinder, i)
                {
                    search.used[i as usize] = true;
                }
            }
        }
    }

    /// The cylinder through the two facets of a link, if they can be two sides
    /// of one.
    fn start(&self, seed: u32, uneven: bool, owner: &[u32]) -> Option<Cylinder> {
        let link = &self.links[seed as usize];
        let [a, b] = link.facets;
        if owner[a as usize] != NONE || owner[b as usize] != NONE {
            return None;
        }
        let [start, end] = link.vertices.map(|v| self.vertex(v));
        let length = start.distance(end);
        if length <= THIN * self.tolerance {
            return None;
        }
        let axis = (end - start) / length;
        let widths = [a, b].map(|f| self.width(f, link));
        let widest = widths[0].max(widths[1]);
        let same = (widths[0] - widths[1]).abs() <= SAME_WIDTH * widest + THIN * self.tolerance;
        if same == uneven || !ALIKE_WIDTHS.contains(&(widths[0] / widths[1])) {
            return None;
        }
        // Three points of the circle: on the shared line, taken as the
        // origin, and on the far side of both facets.
        let far = |facet: u32, width: f64| {
            let across = self.facets.normals[facet as usize]
                .cross(axis)
                .normalize_or_zero();
            let inward = (self.facets.centers[facet as usize] - start).dot(across);
            across * width.copysign(inward)
        };
        let (p, q) = (far(a, widths[0]), far(b, widths[1]));
        let cross = p.cross(q);
        let doubled = 2.0 * cross.length_squared();
        if doubled <= 0.0 {
            return None;
        }
        let to_center = (q * p.length_squared() - p * q.length_squared()).cross(cross) / doubled;
        let radius = to_center.length();
        if !radius.is_finite() || radius <= THIN * self.tolerance {
            return None;
        }
        let normals = [a, b].map(|f| self.facets.normals[f as usize]);
        Some(Cylinder {
            origin: start + to_center,
            axis,
            radius,
            side: if to_center.dot(normals[0]) < 0.0 {
                1.0
            } else {
                -1.0
            },
            width: widest,
            arc: radius * (1.0 - normals[0].dot(normals[1])).max(0.0),
            tilt: FLAT_ANGLE + 2.0 * self.tolerance / length,
            facets: vec![a, b],
        })
    }

    /// Adds neighbors while they fit, then tells whether the result is exact,
    /// with the final tolerance. `None` when not even the first two facets fit.
    /// The facets are left stamped in `search`, the nearest ones first in the
    /// cylinder.
    fn extend(
        &self,
        mut cylinder: Cylinder,
        arc_tolerance: f64,
        owner: &[u32],
        search: &mut Search,
    ) -> Option<(Cylinder, bool)> {
        let slack = THIN * self.tolerance + arc_tolerance * cylinder.arc;
        if !cylinder
            .facets
            .iter()
            .all(|&f| self.fits(&cylinder, f, slack))
        {
            return None;
        }
        search.stamp += 1;
        for &f in &cylinder.facets {
            search.stamps[f as usize] = search.stamp;
        }
        let mut next = 0;
        while next < cylinder.facets.len() {
            let facet = cylinder.facets[next];
            next += 1;
            for &i in self.links_of.get(facet) {
                let other = self.links[i as usize].other(facet);
                if search.contains(other)
                    || owner[other as usize] != NONE
                    || !self.is_side(&cylinder, i)
                    || !self.is_on_circle(&cylinder, i, slack)
                    || !self.fits(&cylinder, other, slack)
                {
                    continue;
                }
                search.stamps[other as usize] = search.stamp;
                cylinder.facets.push(other);
                // More sides give a more accurate circle.
                let count = cylinder.facets.len();
                if count >= 4 && count.is_power_of_two() {
                    self.refit(&mut cylinder, search);
                }
            }
        }
        #[cfg(test)]
        {
            search.followed += cylinder.facets.len();
        }
        self.refit(&mut cylinder, search);
        let slack = THIN * self.tolerance + FINAL_ARC_TOLERANCE * cylinder.arc;
        let exact = self
            .inner_sides(&cylinder, search)
            .into_iter()
            .all(|i| self.is_on_circle(&cylinder, i, slack))
            && cylinder
                .facets
                .iter()
                .all(|&f| self.fits(&cylinder, f, slack));
        // Along the axis, near the face.
        let center = cylinder
            .facets
            .iter()
            .map(|&f| self.facets.centers[f as usize])
            .sum::<DVec3>()
            / cylinder.facets.len() as f64;
        cylinder.origin += cylinder.axis * (center - cylinder.origin).dot(cylinder.axis);
        Some((cylinder, exact))
    }

    /// Whether a link runs along the cylinder.
    fn is_side(&self, cylinder: &Cylinder, link: u32) -> bool {
        let [a, b] = self.links[link as usize].vertices.map(|v| self.vertex(v));
        let length = a.distance(b);
        length > 0.0
            && (b - a).cross(cylinder.axis).length() <= AXIS_ANGLE * length + THIN * self.tolerance
    }

    /// Whether a link lies on the surface of the cylinder.
    fn is_on_circle(&self, cylinder: &Cylinder, link: u32, slack: f64) -> bool {
        self.links[link as usize]
            .vertices
            .iter()
            .all(|&v| (cylinder.distance(self.vertex(v)) - cylinder.radius).abs() <= slack)
    }

    /// The two corners of a facet farthest apart across the cylinder.
    fn borders(&self, cylinder: &Cylinder, facet: u32) -> [DVec3; 2] {
        let across = self.facets.normals[facet as usize].cross(cylinder.axis);
        let mut low = (f64::INFINITY, DVec3::ZERO);
        let mut high = (f64::NEG_INFINITY, DVec3::ZERO);
        for p in self.corners(facet) {
            let position = p.dot(across);
            if position < low.0 {
                low = (position, p);
            }
            if position > high.0 {
                high = (position, p);
            }
        }
        [low.1, high.1]
    }

    /// Whether a facet is inscribed in the cylinder: parallel to the axis,
    /// facing the right side, with no point outside the circle or far inside.
    fn fits(&self, cylinder: &Cylinder, facet: u32, slack: f64) -> bool {
        let normal = self.facets.normals[facet as usize];
        if normal.dot(cylinder.axis).abs() > cylinder.tilt {
            return false;
        }
        // The middle of a side is nearer to the axis than its borders.
        let half_step = (SMOOTH_ANGLE_DEG * 0.5 + 1.0).to_radians();
        let nearest = cylinder.radius * half_step.cos() - slack;
        let center = self.facets.centers[facet as usize] - cylinder.origin;
        let height = center.dot(normal) * cylinder.side;
        if height < nearest {
            return false;
        }
        let inscribed = self.corners(facet).all(|p| {
            let distance = cylinder.distance(p);
            distance >= nearest && distance <= cylinder.radius + slack
        });
        // Either a side like the others, possibly cut lengthwise by something
        // else, or a side of another width with both borders on the circle.
        inscribed
            && ((height - cylinder.apothem()).abs() <= slack
                || self
                    .borders(cylinder, facet)
                    .iter()
                    .all(|&p| (cylinder.distance(p) - cylinder.radius).abs() <= slack))
    }

    /// The links along the cylinder between two of its facets.
    fn inner_sides(&self, cylinder: &Cylinder, search: &Search) -> Vec<u32> {
        cylinder
            .facets
            .iter()
            .flat_map(|&f| {
                self.links_of
                    .get(f)
                    .iter()
                    .copied()
                    // Each link once.
                    .filter(move |&i| self.links[i as usize].facets[0] == f)
            })
            .filter(|&i| {
                search.contains(self.links[i as usize].facets[1]) && self.is_side(cylinder, i)
            })
            .collect()
    }

    /// Recomputes axis and circle from the lines between the facets.
    fn refit(&self, cylinder: &mut Cylinder, search: &Search) {
        let sides = self.inner_sides(cylinder, search);
        let lines: Vec<[DVec3; 2]> = sides
            .iter()
            .map(|&i| self.links[i as usize].vertices.map(|v| self.vertex(v)))
            .collect();
        let axis = lines
            .iter()
            .map(|[a, b]| (*b - *a) * (*b - *a).dot(cylinder.axis).signum())
            .sum::<DVec3>()
            .normalize_or_zero();
        if axis == DVec3::ZERO {
            return;
        }
        let mut points: Vec<DVec3> = lines.into_iter().flatten().collect();
        if sides.len() < 5 {
            // Few lines: also use the far borders of the whole sides.
            for &f in &cylinder.facets {
                let [p, q] = self.borders(cylinder, f);
                if (q - p).cross(cylinder.axis).length() >= (1.0 - SAME_WIDTH) * cylinder.width {
                    points.extend([p, q]);
                }
            }
        }
        if let Some((center, radius)) = fit_circle(&points, axis) {
            // An unstable fit (few sides close together) is ignored.
            if (radius - cylinder.radius).abs() <= 0.1 * cylinder.radius {
                cylinder.origin = center;
                cylinder.radius = radius;
                cylinder.axis = axis;
            }
        }
    }

    /// Number of different directions the facets face, up to what matters (a
    /// side cut in two counts once).
    fn count_sides(&self, cylinder: &Cylinder) -> usize {
        let mut directions: Vec<DVec3> = Vec::with_capacity(MIN_UNEVEN_SIDES);
        for &f in &cylinder.facets {
            let normal = self.facets.normals[f as usize];
            if directions
                .iter()
                .all(|d| d.cross(normal).length() > FLAT_ANGLE || d.dot(normal) < 0.0)
            {
                directions.push(normal);
                if directions.len() == MIN_UNEVEN_SIDES {
                    break;
                }
            }
        }
        directions.len()
    }

    /// Whether the surface does not go on, around the axis, with other sides
    /// like those of the cylinder.
    fn is_isolated(&self, cylinder: &Cylinder, owner: &[u32], search: &Search) -> bool {
        cylinder.facets.iter().all(|&f| {
            self.links_of.get(f).iter().all(|&i| {
                let link = &self.links[i as usize];
                let other = link.other(f);
                search.contains(other)
                    || owner[other as usize] != NONE
                    || !self.is_side(cylinder, i)
                    || !ALIKE_WIDTHS.contains(&(self.width(other, link) / cylinder.width))
            })
        })
    }

    /// For the two ends of one side of the cylinder, whether it continues
    /// smoothly into a facet of comparable length for which `counts` holds.
    fn continued_ends(
        &self,
        cylinder: &Cylinder,
        facet: u32,
        counts: impl Fn(u32) -> bool,
    ) -> [bool; 2] {
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in self.corners(facet) {
            let position = p.dot(cylinder.axis);
            low = low.min(position);
            high = high.max(position);
        }
        let mut ends = [false; 2];
        for &i in self.links_of.get(facet) {
            let link = &self.links[i as usize];
            let other = link.other(facet);
            if !counts(other) || self.is_side(cylinder, i) {
                continue;
            }
            if self.width(other, link) < SLICE_LENGTH_RATIO * (high - low) {
                continue;
            }
            let [a, b] = link.vertices.map(|v| self.vertex(v));
            let position = ((a + b) * 0.5).dot(cylinder.axis);
            ends[usize::from(position > (low + high) * 0.5)] = true;
        }
        ends
    }

    /// Whether the cylinder is only a slice of a larger curved surface.
    fn is_slice(&self, cylinder: &Cylinder, inside: impl Fn(u32) -> bool) -> bool {
        let continued = cylinder
            .facets
            .iter()
            .filter(|&&f| self.continued_ends(cylinder, f, |g| !inside(g)) == [true, true])
            .count();
        continued * 2 > cylinder.facets.len()
    }

    /// Whether the cylinder continues, at one end, into such slices.
    fn continues_into(&self, cylinder: &Cylinder, sliced: impl Fn(u32) -> bool) -> bool {
        let continued = cylinder
            .facets
            .iter()
            .filter(|&&f| self.continued_ends(cylinder, f, &sliced) != [false, false])
            .count();
        continued * 2 > cylinder.facets.len()
    }
}

/// Bookkeeping of the search for cylinders.
struct Search {
    /// Links that need not start another search.
    used: Vec<bool>,
    /// Links that started a search which found an exact cylinder, but with too
    /// few sides for the first pass.
    few_sides: Vec<bool>,
    /// Facets of the cylinder being grown have the current stamp.
    stamps: Vec<u32>,
    stamp: u32,
    /// Facets of all the cylinders grown so far.
    #[cfg(test)]
    followed: usize,
}

impl Search {
    fn new(curved: &Curved) -> Self {
        Self {
            used: vec![false; curved.links.len()],
            few_sides: vec![false; curved.links.len()],
            stamps: vec![0; curved.facets.len()],
            stamp: 0,
            #[cfg(test)]
            followed: 0,
        }
    }

    fn contains(&self, facet: u32) -> bool {
        self.stamps[facet as usize] == self.stamp
    }
}

/// Representative of a set in a union-find forest.
fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        let up = parent[parent[i as usize] as usize];
        parent[i as usize] = up;
        i = up;
    }
    i
}

/// Least-squares circle through points, seen along `axis`: center (at the
/// average position along the axis) and radius.
fn fit_circle(points: &[DVec3], axis: DVec3) -> Option<(DVec3, f64)> {
    if points.len() < 3 {
        return None;
    }
    let count = points.len() as f64;
    let mean = points.iter().copied().sum::<DVec3>() / count;
    let (u, v) = axis.any_orthonormal_pair();
    // With coordinates relative to the mean, the center (x, y) solves
    //   uu x + uv y = ur / 2,  uv x + vv y = vr / 2.
    let (mut uu, mut uv, mut vv, mut ur, mut vr) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for &p in points {
        let q = DVec2::new((p - mean).dot(u), (p - mean).dot(v));
        let squared = q.length_squared();
        uu += q.x * q.x;
        uv += q.x * q.y;
        vv += q.y * q.y;
        ur += q.x * squared;
        vr += q.y * squared;
    }
    let determinant = uu * vv - uv * uv;
    if determinant <= 1e-14 * (uu + vv) * (uu + vv) {
        return None; // on a line
    }
    let x = (ur * vv - vr * uv) / (2.0 * determinant);
    let y = (vr * uu - ur * uv) / (2.0 * determinant);
    let radius = (x * x + y * y + (uu + vv) / count).sqrt();
    radius.is_finite().then(|| (mean + u * x + v * y, radius))
}

// -------------------------------------------------------------------- faces

fn build_faces(
    mesh: &Mesh,
    facets: &Facets,
    group: &[u32],
    cylinders: &[Cylinder],
) -> (Vec<Face>, Vec<u32>) {
    let mut members = vec![0u32; facets.len()];
    for &g in group {
        members[g as usize] += 1;
    }
    let mut kinds: Vec<FaceKind> = (0..facets.len())
        .map(|f| {
            if members[f] == 1 && facets.normals[f] != DVec3::ZERO {
                FaceKind::Plane {
                    origin: facets.centers[f],
                    normal: facets.normals[f],
                }
            } else {
                FaceKind::Other
            }
        })
        .collect();
    for cylinder in cylinders {
        kinds[cylinder.facets[0] as usize] = FaceKind::Cylinder {
            origin: cylinder.origin,
            axis: cylinder.axis,
            radius: cylinder.radius,
        };
    }

    // Numbered by their first triangle.
    let mut face_of_group = vec![NONE; facets.len()];
    let mut faces: Vec<Face> = Vec::new();
    let mut triangle_faces = Vec::with_capacity(mesh.triangle_count());
    for (t, &facet) in facets.of_triangle.iter().enumerate() {
        let g = group[facet as usize] as usize;
        if face_of_group[g] == NONE {
            face_of_group[g] = faces.len() as u32;
            faces.push(Face {
                kind: kinds[g],
                triangles: Vec::new(),
                area: 0.0,
            });
        }
        let face = face_of_group[g];
        faces[face as usize].triangles.push(t as u32);
        triangle_faces.push(face);
    }
    for (f, &g) in group.iter().enumerate() {
        faces[face_of_group[g as usize] as usize].area += facets.areas[f];
    }
    (faces, triangle_faces)
}

// -------------------------------------------------------------------- edges

/// A mesh edge on the border of a face.
struct Segment {
    vertices: [u32; 2],
    /// Faces on its sides in ascending order; [`NONE`] is last.
    faces: [u32; 2],
}

impl Segment {
    fn other(&self, vertex: u32) -> u32 {
        if self.vertices[0] == vertex {
            self.vertices[1]
        } else {
            self.vertices[0]
        }
    }
}

struct Outlines<'a> {
    mesh: &'a Mesh,
    segments: Vec<Segment>,
    segments_of: Groups,
    tolerance: f64,
}

impl<'a> Outlines<'a> {
    fn new(
        mesh: &'a Mesh,
        facets: &Facets,
        triangle_faces: &[u32],
        edges: &[MeshEdge],
        tolerance: f64,
    ) -> Self {
        let smooth_cos = SMOOTH_ANGLE_DEG.to_radians().cos();
        // A crease inside a curved face (one that fades out) is an edge too.
        let is_crease = |[a, b]: [u32; 2]| {
            let (a, b) = (
                facets.of_triangle[a as usize],
                facets.of_triangle[b as usize],
            );
            let (m, n) = (facets.normals[a as usize], facets.normals[b as usize]);
            a != b && m != DVec3::ZERO && n != DVec3::ZERO && m.dot(n) < smooth_cos
        };
        let segments: Vec<Segment> = edges
            .iter()
            .filter_map(|e| {
                let mut faces = e
                    .triangles
                    .map(|t| triangle_faces.get(t as usize).copied().unwrap_or(NONE));
                faces.sort_unstable();
                let border = !e.regular || faces[0] != faces[1] || is_crease(e.triangles);
                border.then_some(Segment {
                    vertices: e.vertices,
                    faces,
                })
            })
            .collect();
        let segments_of = Groups::new(
            mesh.vertices.len(),
            segments
                .iter()
                .enumerate()
                .flat_map(|(i, s)| s.vertices.map(|v| (v, i as u32))),
        );
        Self {
            mesh,
            segments,
            segments_of,
            tolerance,
        }
    }

    fn vertex(&self, v: u32) -> DVec3 {
        self.mesh.vertices[v as usize]
    }

    /// The segment that continues `segment` beyond `vertex`: between the same
    /// faces, without a corner, and the only one.
    fn next(&self, segment: u32, vertex: u32) -> Option<u32> {
        let current = &self.segments[segment as usize];
        let mut others = self
            .segments_of
            .get(vertex)
            .iter()
            .copied()
            .filter(|&i| i != segment && self.segments[i as usize].faces == current.faces);
        let next = others.next()?;
        if others.next().is_some() {
            return None;
        }
        let corner = self.vertex(vertex);
        let incoming = corner - self.vertex(current.other(vertex));
        let outgoing = self.vertex(self.segments[next as usize].other(vertex)) - corner;
        (incoming
            .normalize_or_zero()
            .dot(outgoing.normalize_or_zero())
            > EDGE_CORNER_COS)
            .then_some(next)
    }

    fn edges(&self) -> Vec<Edge> {
        let mut visited = vec![false; self.segments.len()];
        let mut edges = Vec::new();
        for first in 0..self.segments.len() as u32 {
            if visited[first as usize] {
                continue;
            }
            visited[first as usize] = true;
            let segment = &self.segments[first as usize];
            let [start, end] = segment.vertices;
            let mut chain = VecDeque::from([start, end]);
            let mut closed = false;
            let (mut current, mut at) = (first, end);
            while let Some(next) = self.next(current, at) {
                if next == first {
                    // Back at the start, which is already in the chain.
                    closed = true;
                    chain.pop_back();
                    break;
                }
                if visited[next as usize] {
                    break;
                }
                visited[next as usize] = true;
                at = self.segments[next as usize].other(at);
                chain.push_back(at);
                current = next;
            }
            if !closed {
                (current, at) = (first, start);
                while let Some(next) = self.next(current, at) {
                    if visited[next as usize] {
                        break;
                    }
                    visited[next as usize] = true;
                    at = self.segments[next as usize].other(at);
                    chain.push_front(at);
                    current = next;
                }
            }
            let points: Vec<DVec3> = chain.into_iter().map(|v| self.vertex(v)).collect();
            edges.push(Edge {
                kind: self.classify(&points, closed),
                points,
                closed,
                faces: segment.faces.map(|f| (f != NONE).then_some(f)),
            });
        }
        edges
    }

    fn classify(&self, points: &[DVec3], closed: bool) -> EdgeKind {
        let slack = THIN * self.tolerance;
        let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
            return EdgeKind::Other;
        };
        let distance_from_line = |p: DVec3, a: DVec3, b: DVec3| {
            let direction = (b - a).normalize_or_zero();
            (p - a).cross(direction).length()
        };
        if !closed
            && first != last
            && points
                .iter()
                .all(|&p| distance_from_line(p, first, last) <= slack)
        {
            return EdgeKind::Line;
        }

        // Only the corners of the polygon are on the circle: points in the
        // middle of its sides (where something else touches it) are not.
        let count = points.len();
        let corners: Vec<DVec3> = (0..count)
            .filter(|&i| {
                if !closed && (i == 0 || i == count - 1) {
                    return true;
                }
                let (before, after) = (points[(i + count - 1) % count], points[(i + 1) % count]);
                distance_from_line(points[i], before, after) > slack
            })
            .map(|i| points[i])
            .collect();
        // Three points are on a circle by definition.
        if corners.len() < 4 {
            return EdgeKind::Other;
        }
        let slack = |radius: f64| slack + CIRCLE_TOLERANCE * radius;
        if let Some(circle) = circle_through(&corners, slack) {
            return circle;
        }
        // An arc cut in the middle of its first or last side ends slightly
        // inside the circle.
        if !closed
            && let [first, inner @ .., last] = corners.as_slice()
            && inner.len() >= 4
            && let Some(circle) = circle_through(inner, slack)
            && let EdgeKind::Circle {
                center,
                axis,
                radius,
            } = circle
        {
            let half_step = (SMOOTH_ANGLE_DEG * 0.5 + 1.0).to_radians();
            let inside = [first, last].into_iter().all(|&p| {
                let v = p - center;
                let height = v.dot(axis);
                let distance = (v - axis * height).length();
                height.abs() <= slack(radius)
                    && distance <= radius + slack(radius)
                    && distance >= radius * half_step.cos()
            });
            if inside {
                return circle;
            }
        }
        EdgeKind::Other
    }
}

/// The circle through all the points, in order around it, if there is one;
/// `slack` is the allowed distance for a radius.
fn circle_through(points: &[DVec3], slack: impl Fn(f64) -> f64) -> Option<EdgeKind> {
    let axis = points
        .windows(2)
        .map(|w| (w[0] - points[0]).cross(w[1] - points[0]))
        .sum::<DVec3>()
        .normalize_or_zero();
    if axis == DVec3::ZERO {
        return None;
    }
    let (center, radius) = fit_circle(points, axis)?;
    let slack = slack(radius);
    let round = points.iter().all(|&p| {
        let v = p - center;
        let height = v.dot(axis);
        let distance = (v - axis * height).length();
        height.abs() <= slack && (distance - radius).abs() <= slack
    });
    round.then_some(EdgeKind::Circle {
        center,
        axis,
        radius,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    /// Straight extrusion of a convex, counter-clockwise outline.
    fn prism(outline: &[DVec2], height: f64) -> Mesh {
        let n = outline.len() as u32;
        let mut mesh = Mesh::new();
        for z in [0.0, height] {
            mesh.vertices.extend(outline.iter().map(|p| p.extend(z)));
        }
        for i in 1..n - 1 {
            mesh.triangles.push([0, i + 1, i]);
            mesh.triangles.push([n, n + i, n + i + 1]);
        }
        for i in 0..n {
            let j = (i + 1) % n;
            mesh.triangles.push([i, j, n + j]);
            mesh.triangles.push([i, n + j, n + i]);
        }
        mesh
    }

    /// Points on a circle, like OpenSCAD's `circle()`.
    fn circle(center: DVec2, radius: f64, sides: u32) -> Vec<DVec2> {
        (0..sides)
            .map(|i| center + DVec2::from_angle(TAU * f64::from(i) / f64::from(sides)) * radius)
            .collect()
    }

    fn rectangle(w: f64, h: f64) -> Vec<DVec2> {
        vec![
            DVec2::ZERO,
            DVec2::new(w, 0.0),
            DVec2::new(w, h),
            DVec2::new(0.0, h),
        ]
    }

    /// Rectangle with rounded corners of `steps` sides each.
    fn rounded(w: f64, h: f64, radius: f64, steps: u32) -> Vec<DVec2> {
        let corners = [(w, 0.0, -0.5), (w, h, 0.0), (0.0, h, 0.5), (0.0, 0.0, 1.0)];
        corners
            .iter()
            .flat_map(|&(x, y, turn)| {
                (0..=steps).map(move |i| {
                    let angle = turn * PI + f64::from(i) / f64::from(steps) * PI * 0.5;
                    DVec2::new(x, y) + DVec2::from_angle(angle) * radius
                })
            })
            .collect()
    }

    /// Surface of revolution of a profile (radius, z) from the bottom pole to
    /// the top one, closed by flat caps where the radius is not 0.
    fn revolve(profile: &[DVec2], sides: u32) -> Mesh {
        let mut soup = Vec::new();
        let at = |p: DVec2, i: u32| {
            let i = i % sides;
            (DVec2::from_angle(TAU * f64::from(i) / f64::from(sides)) * p.x).extend(p.y)
        };
        for pair in profile.windows(2) {
            for i in 0..sides {
                let (a, b) = (at(pair[0], i), at(pair[0], i + 1));
                let (c, d) = (at(pair[1], i + 1), at(pair[1], i));
                soup.push([a, b, c]);
                soup.push([a, c, d]);
            }
        }
        let (bottom, top) = (profile[0], profile[profile.len() - 1]);
        for i in 1..sides - 1 {
            soup.push([at(bottom, 0), at(bottom, i + 1), at(bottom, i)]);
            soup.push([at(top, 0), at(top, i), at(top, i + 1)]);
        }
        Mesh::from_triangle_soup(soup)
    }

    /// Profile of OpenSCAD's `sphere()`: rings half a step off the poles.
    fn sphere_profile(radius: f64, sides: u32) -> Vec<DVec2> {
        let rings = sides.div_ceil(2);
        (0..rings)
            .map(|i| {
                let angle = PI * (f64::from(i) + 0.5) / f64::from(rings);
                DVec2::new(angle.sin(), -angle.cos()) * radius
            })
            .collect()
    }

    /// Rounded to 32 bits, like an STL file.
    fn as_stl(mesh: &Mesh) -> Mesh {
        Mesh::from_triangle_soup(mesh.triangles().map(|t| t.map(|p| p.as_vec3().as_dvec3())))
    }

    /// Numbers of planes, cylinders and other faces.
    fn faces(topology: &Topology) -> [usize; 3] {
        let mut counts = [0; 3];
        for face in topology.faces() {
            counts[match face.kind {
                FaceKind::Plane { .. } => 0,
                FaceKind::Cylinder { .. } => 1,
                FaceKind::Other => 2,
            }] += 1;
        }
        counts
    }

    /// Numbers of lines, circles and other edges.
    fn edges(topology: &Topology) -> [usize; 3] {
        let mut counts = [0; 3];
        for edge in topology.edges() {
            counts[match edge.kind {
                EdgeKind::Line => 0,
                EdgeKind::Circle { .. } => 1,
                EdgeKind::Other => 2,
            }] += 1;
        }
        counts
    }

    #[test]
    fn box_has_six_faces_and_twelve_edges() {
        let mesh = prism(&rectangle(20.0, 10.0), 5.0);
        let topology = Topology::new(&mesh, None);
        assert_eq!(faces(&topology), [6, 0, 0]);
        assert_eq!(edges(&topology), [12, 0, 0]);
        let top = topology
            .faces()
            .iter()
            .position(|f| matches!(f.kind, FaceKind::Plane { normal, .. } if normal.z > 0.5))
            .expect("top");
        let face = &topology.faces()[top];
        assert!((face.area - 200.0).abs() < 1e-9);
        let FaceKind::Plane { origin, normal } = face.kind else {
            unreachable!()
        };
        assert!(origin.abs_diff_eq(DVec3::new(10.0, 5.0, 5.0), 1e-9));
        assert!(normal.abs_diff_eq(DVec3::Z, 1e-12));
        let [along, across] = topology.face_size(&mesh, top).expect("size");
        assert!((along - 20.0).abs() < 1e-9 && (across - 10.0).abs() < 1e-9);
        for (t, &f) in topology.triangle_faces.iter().enumerate() {
            assert!(topology.faces()[f as usize].triangles.contains(&(t as u32)));
            assert_eq!(topology.face_of(t), Some(f as usize));
        }
        assert_eq!(topology.face_mesh(&mesh, top).surface_area(), 200.0);
        for edge in topology.edges() {
            assert!(edge.faces[0].is_some() && edge.faces[1].is_some());
            assert_ne!(edge.faces[0], edge.faces[1]);
        }
    }

    #[test]
    fn cylinder_has_three_faces_and_two_circles() {
        for sides in [16, 32, 100, 360] {
            let mesh = prism(&circle(DVec2::new(3.0, 4.0), 5.0, sides), 10.0);
            for mesh in [as_stl(&mesh), mesh] {
                let topology = Topology::new(&mesh, None);
                assert_eq!(faces(&topology), [2, 1, 0], "{sides}");
                assert_eq!(edges(&topology), [0, 2, 0], "{sides}");
                for (i, face) in topology.faces().iter().enumerate() {
                    if let FaceKind::Cylinder {
                        origin,
                        axis,
                        radius,
                    } = face.kind
                    {
                        assert!((radius - 5.0).abs() < 1e-4, "{sides}: {radius}");
                        assert!(axis.z.abs() > 1.0 - 1e-9);
                        assert!(origin.abs_diff_eq(DVec3::new(3.0, 4.0, 5.0), 1e-3));
                        let size = topology.face_size(&mesh, i).expect("size");
                        assert!((size[0] - 10.0).abs() < 1e-3);
                    }
                }
                for edge in topology.edges() {
                    assert!(edge.closed);
                    assert_eq!(edge.points.len(), sides as usize);
                    assert_eq!(edge.segments().count(), sides as usize);
                    let EdgeKind::Circle { center, radius, .. } = edge.kind else {
                        panic!("{edge:?}")
                    };
                    assert!((radius - 5.0).abs() < 1e-4);
                    assert!(center.truncate().abs_diff_eq(DVec2::new(3.0, 4.0), 1e-4));
                }
            }
        }
    }

    #[test]
    fn cylinder_with_few_sides_is_a_prism() {
        let mesh = prism(&circle(DVec2::ZERO, 5.0, 8), 10.0);
        let topology = Topology::new(&mesh, None);
        assert_eq!(faces(&topology), [10, 0, 0]);
        assert_eq!(edges(&topology), [24, 0, 0]);
    }

    #[test]
    fn flat_faces_stay_apart_from_the_roundings() {
        // Also with flat faces hardly wider than the sides of the rounding.
        for (w, h, steps) in [
            (20.0, 10.0, 8),
            (20.0, 10.0, 25),
            (0.7, 0.6, 8),
            (20.0, 0.6, 4),
        ] {
            let mesh = prism(&rounded(w, h, 3.0, steps), 5.0);
            for mesh in [as_stl(&mesh), mesh] {
                let topology = Topology::new(&mesh, None);
                assert_eq!(faces(&topology), [6, 4, 0], "{w} {h} {steps}");
                // Per level: 4 lines, 4 arcs; then the 8 tangent lines.
                assert_eq!(edges(&topology), [16, 8, 0], "{w} {h} {steps}");
                for face in topology.faces() {
                    if let FaceKind::Cylinder { radius, .. } = face.kind {
                        assert!((radius - 3.0).abs() < 1e-3, "{radius}");
                    }
                }
            }
        }
    }

    #[test]
    fn sphere_is_one_face() {
        for sides in [16, 32, 100] {
            let mesh = revolve(&sphere_profile(10.0, sides), sides);
            let topology = Topology::new(&mesh, None);
            assert_eq!(faces(&topology), [0, 0, 1], "{sides}");
            assert!(topology.edges().is_empty(), "{sides}");
        }
    }

    #[test]
    fn fine_spheres_are_not_searched_from_every_side() {
        // How many times each facet is followed, on average.
        let work = |sides: u32| {
            let mesh = revolve(&sphere_profile(10.0, sides), sides);
            let tolerance = POSITION_TOLERANCE * model_scale(&mesh.bounds());
            let edges = mesh_edges(&mesh);
            let facets = join_coplanar(&mesh, None, &edges, tolerance);
            let curved = Curved::new(&mesh, None, &facets, &edges, tolerance);
            let mut search = Search::new(&curved);
            assert!(curved.find_cylinders(&mut search).is_empty(), "{sides}");
            search.followed / facets.len()
        };
        let (coarse, fine) = (work(100), work(200));
        // 193 and 320 when every side starts a search.
        assert!(coarse < 100 && fine < 100, "{coarse} {fine}");
    }

    #[test]
    fn cone_is_one_face_with_two_rims() {
        for top in [2.0, 4.8] {
            let profile = [DVec2::new(5.0, 0.0), DVec2::new(top, 10.0)];
            let topology = Topology::new(&revolve(&profile, 48), None);
            assert_eq!(faces(&topology), [2, 0, 1], "{top}");
            assert_eq!(edges(&topology), [0, 2, 0], "{top}");
        }
    }

    #[test]
    fn capsule_has_a_cylinder_between_two_caps() {
        let mut profile = sphere_profile(4.0, 32);
        for p in &mut profile[8..] {
            p.y += 20.0;
        }
        let topology = Topology::new(&revolve(&profile, 32), None);
        assert_eq!(faces(&topology), [0, 1, 2]);
        assert_eq!(edges(&topology), [0, 2, 0]);
    }

    #[test]
    fn torus_is_one_face_even_when_partial() {
        // A tube bent along `steps` of 64 sides, without end caps.
        let tube = |steps: u32| {
            let at = |i: u32, k: u32| {
                let around = DVec2::from_angle(TAU * f64::from(k % 32) / 32.0) * 3.0;
                let along = DVec2::from_angle(TAU * f64::from(i % 64) / 64.0);
                (along * (20.0 + around.x)).extend(around.y)
            };
            let mut soup = Vec::new();
            for i in 0..steps {
                for k in 0..32 {
                    let (a, b) = (at(i, k), at(i + 1, k));
                    let (c, d) = (at(i + 1, k + 1), at(i, k + 1));
                    soup.push([a, b, c]);
                    soup.push([a, c, d]);
                }
            }
            Mesh::from_triangle_soup(soup)
        };
        let whole = Topology::new(&tube(64), None);
        assert_eq!(faces(&whole), [0, 0, 1]);
        assert!(whole.edges().is_empty());
        let quarter = Topology::new(&tube(16), None);
        assert_eq!(faces(&quarter), [0, 0, 1]);
        assert_eq!(edges(&quarter), [0, 2, 0]);
        // Open ends have a face on one side only.
        assert!(quarter.edges().iter().all(|e| e.faces[1].is_none()));
    }

    #[test]
    fn slightly_bent_plates_keep_their_faces() {
        // A roof: two slopes at 10° from the horizontal, same width.
        let rise = 10f64.to_radians().tan() * 10.0;
        let outline = [
            DVec2::ZERO,
            DVec2::new(20.0, 0.0),
            DVec2::new(20.0, 5.0),
            DVec2::new(10.0, 5.0 + rise),
            DVec2::new(0.0, 5.0),
        ];
        let topology = Topology::new(&prism(&outline, 30.0), None);
        assert_eq!(faces(&topology), [7, 0, 0]);
        assert_eq!(edges(&topology), [15, 0, 0]);
    }

    #[test]
    fn faces_do_not_span_labels() {
        // A bar of two flush cubes: each half has its own label.
        let outline = [
            DVec2::ZERO,
            DVec2::new(10.0, 0.0),
            DVec2::new(20.0, 0.0),
            DVec2::new(20.0, 10.0),
            DVec2::new(10.0, 10.0),
            DVec2::new(0.0, 10.0),
        ];
        // Caps split along x = 10.
        let mut mesh = Mesh::new();
        for z in [0.0, 10.0] {
            mesh.vertices.extend(outline.iter().map(|p| p.extend(z)));
        }
        for [a, b, c, d] in [[0u32, 1, 4, 5], [1, 2, 3, 4]] {
            mesh.triangles.push([a, c, b]);
            mesh.triangles.push([a, d, c]);
            mesh.triangles.push([6 + a, 6 + b, 6 + c]);
            mesh.triangles.push([6 + a, 6 + c, 6 + d]);
        }
        for i in 0..6 {
            let j = (i + 1) % 6;
            mesh.triangles.push([i, j, 6 + j]);
            mesh.triangles.push([i, 6 + j, 6 + i]);
        }
        let merged = Topology::new(&mesh, None);
        assert_eq!(faces(&merged), [6, 0, 0]);
        // The long edges are whole, with a point in the middle.
        assert_eq!(edges(&merged), [12, 0, 0]);
        assert_eq!(
            merged
                .edges()
                .iter()
                .filter(|e| e.points.len() == 3)
                .count(),
            4
        );

        let labels: Vec<u32> = mesh
            .triangles()
            .map(|t| u32::from(t.iter().map(|p| p.x).sum::<f64>() > 30.0))
            .collect();
        let split = Topology::new(&mesh, Some(&labels));
        assert_eq!(faces(&split), [10, 0, 0]);
        assert_eq!(edges(&split), [20, 0, 0]);
        // Labels that do not match the mesh are ignored.
        assert_eq!(faces(&Topology::new(&mesh, Some(&[1]))), [6, 0, 0]);
    }

    #[test]
    fn arcs_are_circles_and_ellipses_are_not() {
        let mut ellipse = circle(DVec2::ZERO, 5.0, 64);
        for p in &mut ellipse {
            p.x *= 1.5;
        }
        let topology = Topology::new(&prism(&ellipse, 10.0), None);
        assert_eq!(faces(&topology), [2, 0, 1]);
        assert_eq!(edges(&topology), [0, 0, 2]);
    }

    #[test]
    fn cylinder_cut_lengthwise_keeps_its_side() {
        // Cut off at x = 2.2, in the middle of a side.
        let mut outline: Vec<DVec2> = Vec::new();
        let round = circle(DVec2::ZERO, 5.0, 32);
        for (i, &p) in round.iter().enumerate() {
            let q = round[(i + 1) % round.len()];
            if p.x <= 2.2 {
                outline.push(p);
            }
            if (p.x - 2.2) * (q.x - 2.2) < 0.0 {
                outline.push(p + (q - p) * ((2.2 - p.x) / (q.x - p.x)));
            }
        }
        let topology = Topology::new(&prism(&outline, 10.0), None);
        assert_eq!(faces(&topology), [3, 1, 0]);
        // The rims are arcs whose last sides end inside the circle.
        assert_eq!(edges(&topology), [4, 2, 0]);
    }

    #[test]
    fn single_triangle_is_a_plane_with_open_edges() {
        let mesh = Mesh::from_triangle_soup([[DVec3::ZERO, DVec3::X, DVec3::Y]]);
        let topology = Topology::new(&mesh, None);
        assert_eq!(faces(&topology), [1, 0, 0]);
        assert_eq!(edges(&topology), [3, 0, 0]);
        assert_eq!(topology.edges()[0].faces, [Some(0), None]);
        assert!(Topology::new(&Mesh::new(), None).faces().is_empty());
    }

    #[test]
    fn circle_fit() {
        let points: Vec<DVec3> = (0..5)
            .map(|i| {
                (DVec2::new(100.0, -50.0) + DVec2::from_angle(0.1 * f64::from(i)) * 7.0).extend(3.0)
            })
            .collect();
        let (center, radius) = fit_circle(&points, DVec3::Z).expect("circle");
        assert!((radius - 7.0).abs() < 1e-6);
        assert!(center.abs_diff_eq(DVec3::new(100.0, -50.0, 3.0), 1e-6));
        let line = [DVec3::ZERO, DVec3::X, DVec3::X * 2.0];
        assert!(fit_circle(&line, DVec3::Z).is_none());
    }
}
