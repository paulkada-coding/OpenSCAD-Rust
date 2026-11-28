//! Polygon meshes with exact OpenSCAD vertex positions, kept outside the
//! kernel until an operation needs a [`Manifold`] (a lone primitive is
//! output as is, like OpenSCAD does).

use std::collections::{HashMap, VecDeque};

use geometry::Mesh;
use geometry::glam::{DMat4, DVec2, DVec3};
#[cfg(test)]
use manifold::Manifold;

use crate::tess;

/// Indexed polygon mesh. Faces are counter-clockwise seen from outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PolySet {
    pub vertices: Vec<DVec3>,
    pub faces: Vec<Vec<u32>>,
}

impl PolySet {
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// Applies an affine transform to every vertex, flipping the faces when
    /// the transform mirrors.
    pub fn transform(&mut self, m: &DMat4) {
        for v in &mut self.vertices {
            *v = transform_point(m, *v);
        }
        if m.determinant() < 0.0 {
            for f in &mut self.faces {
                f.reverse();
            }
        }
    }

    /// Triangle mesh: triangles and convex quads are split directly,
    /// other faces are triangulated in the plane of their normal.
    pub fn triangulate(&self) -> Mesh {
        let mut triangles = Vec::with_capacity(self.faces.len() * 2);
        for face in &self.faces {
            triangulate_face(&self.vertices, face, &mut triangles);
        }
        Mesh {
            vertices: self.vertices.clone(),
            triangles,
        }
    }

    /// Converts to a kernel solid, welding duplicated vertices when needed.
    #[cfg(test)]
    pub fn to_manifold(&self) -> Result<Manifold, manifold::Error> {
        let mesh = self.triangulate();
        match Manifold::from_mesh(&mesh) {
            Ok(m) => Ok(m),
            Err(manifold::Error::NotManifold) => Manifold::from_mesh_merged(&mesh),
            Err(e) => Err(e),
        }
    }
}

/// `m * (p, 1)`, summed like Eigen's matrix-vector product
/// (`((m00 x + m01 y) + m02 z) + m03`).
pub fn transform_point(m: &DMat4, p: DVec3) -> DVec3 {
    let c = &m.to_cols_array_2d();
    DVec3::new(
        c[0][0] * p.x + c[1][0] * p.y + c[2][0] * p.z + c[3][0],
        c[0][1] * p.x + c[1][1] * p.y + c[2][1] * p.z + c[3][1],
        c[0][2] * p.x + c[1][2] * p.y + c[2][2] * p.z + c[3][2],
    )
}

/// Newell normal of a polygon (not normalized; zero when degenerate).
pub fn newell_normal(vertices: &[DVec3], face: &[u32]) -> DVec3 {
    let mut n = DVec3::ZERO;
    for i in 0..face.len() {
        let a = vertices[face[i] as usize];
        let b = vertices[face[(i + 1) % face.len()] as usize];
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n
}

/// Projects onto the coordinate plane most perpendicular to `normal`,
/// keeping the polygon's orientation (counter-clockwise stays so).
pub fn project_to_plane(normal: DVec3, p: DVec3) -> DVec2 {
    let a = normal.abs();
    if a.z >= a.x && a.z >= a.y {
        if normal.z >= 0.0 {
            DVec2::new(p.x, p.y)
        } else {
            DVec2::new(p.y, p.x)
        }
    } else if a.x >= a.y {
        if normal.x >= 0.0 {
            DVec2::new(p.y, p.z)
        } else {
            DVec2::new(p.z, p.y)
        }
    } else if normal.y >= 0.0 {
        DVec2::new(p.z, p.x)
    } else {
        DVec2::new(p.x, p.z)
    }
}

fn triangulate_face(vertices: &[DVec3], face: &[u32], out: &mut Vec<[u32; 3]>) {
    match face.len() {
        0..=2 => {}
        3 => out.push([face[0], face[1], face[2]]),
        _ => {
            let normal = newell_normal(vertices, face);
            if normal == DVec3::ZERO {
                return;
            }
            // Convex faces get OpenSCAD's own diagonals.
            let corners: Vec<DVec3> = face.iter().map(|&i| vertices[i as usize]).collect();
            if let Some(tris) = tess::convex_face(&corners) {
                out.extend(tris.into_iter().map(|t| t.map(|i| face[i])));
                return;
            }
            let pts: Vec<DVec2> = face
                .iter()
                .map(|&i| project_to_plane(normal, vertices[i as usize]))
                .collect();
            for t in manifold::triangulate(&[pts], -1.0) {
                out.push(t.map(|i| face[i]));
            }
        }
    }
}

fn coord_key(v: DVec3) -> [u64; 3] {
    let norm = |x: f64| if x == 0.0 { 0.0_f64 } else { x }.to_bits();
    [norm(v.x), norm(v.y), norm(v.z)]
}

fn orient_component(
    seed: usize,
    tris: &[[u32; 3]],
    vertices: &[DVec3],
    adj: &[[(usize, bool); 3]],
    visited: &mut [bool],
    flip: &mut [bool],
) -> Option<()> {
    let mut queue = VecDeque::new();
    let mut component = Vec::new();
    visited[seed] = true;
    flip[seed] = false;
    queue.push_back(seed);
    while let Some(t) = queue.pop_front() {
        component.push(t);
        for &(nb, same_dir) in &adj[t] {
            let want_flip = flip[t] ^ same_dir;
            if !visited[nb] {
                visited[nb] = true;
                flip[nb] = want_flip;
                queue.push_back(nb);
            } else if flip[nb] != want_flip {
                return None;
            }
        }
    }
    let mut signed_vol6 = 0.0_f64;
    for &t in &component {
        let [a, b, c] = tris[t];
        let (p0, p1, p2) = if flip[t] {
            (
                vertices[a as usize],
                vertices[c as usize],
                vertices[b as usize],
            )
        } else {
            (
                vertices[a as usize],
                vertices[b as usize],
                vertices[c as usize],
            )
        };
        signed_vol6 += p0.dot(p1.cross(p2));
    }
    if signed_vol6 < 0.0 {
        for &t in &component {
            flip[t] = !flip[t];
        }
    }
    Some(())
}

/// Repairs face winding on a closed, orientable edge-manifold polygon soup
/// whose only defect is inconsistent face orientations. Merges duplicate
/// vertex coordinates, checks that every undirected edge has degree 2,
/// propagates consistent winding per connected component, and ensures outward
/// orientation via positive signed volume. Returns `None` if the mesh is
/// open, non-manifold at an edge, or non-orientable.
pub fn repair_closed_orientation(mesh: &Mesh) -> Option<Mesh> {
    if mesh.vertices.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut vert_map: HashMap<[u64; 3], u32> = HashMap::with_capacity(mesh.vertices.len());
    let mut vertices = Vec::with_capacity(mesh.vertices.len());
    let mut remap = Vec::with_capacity(mesh.vertices.len());
    for &v in &mesh.vertices {
        let id = *vert_map.entry(coord_key(v)).or_insert_with(|| {
            let next = vertices.len() as u32;
            vertices.push(v);
            next
        });
        remap.push(id);
    }

    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(mesh.triangles.len());
    for &[a, b, c] in &mesh.triangles {
        let (ra, rb, rc) = (
            *remap.get(a as usize)?,
            *remap.get(b as usize)?,
            *remap.get(c as usize)?,
        );
        if ra != rb && rb != rc && rc != ra {
            tris.push([ra, rb, rc]);
        }
    }
    if tris.is_empty() {
        return None;
    }

    let mut edges: HashMap<(u32, u32), Vec<(usize, bool)>> =
        HashMap::with_capacity(tris.len() * 3 / 2);
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let key = if u < v { (u, v) } else { (v, u) };
            edges.entry(key).or_default().push((ti, u < v));
        }
    }

    let mut adj: Vec<[(usize, bool); 3]> = vec![[(0, false); 3]; tris.len()];
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        for (ei, (u, v)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
            let key = if u < v { (u, v) } else { (v, u) };
            let inc = &edges[&key];
            if inc.len() != 2 {
                return None;
            }
            let other = if inc[0].0 == ti { inc[1] } else { inc[0] };
            adj[ti][ei] = (other.0, other.1 == (u < v));
        }
    }

    let mut visited = vec![false; tris.len()];
    let mut flip = vec![false; tris.len()];
    for seed in 0..tris.len() {
        if !visited[seed] {
            orient_component(seed, &tris, &vertices, &adj, &mut visited, &mut flip)?;
        }
    }

    for (tri, &f) in tris.iter_mut().zip(&flip) {
        if f {
            tri.swap(1, 2);
        }
    }

    Some(Mesh {
        vertices,
        triangles: tris,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concave_face_is_triangulated() {
        // An L-shaped hexagon in the XY plane.
        let vertices = vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(2.0, 0.0, 0.0),
            DVec3::new(2.0, 1.0, 0.0),
            DVec3::new(1.0, 1.0, 0.0),
            DVec3::new(1.0, 2.0, 0.0),
            DVec3::new(0.0, 2.0, 0.0),
        ];
        let ps = PolySet {
            vertices,
            faces: vec![vec![0, 1, 2, 3, 4, 5]],
        };
        let mesh = ps.triangulate();
        assert_eq!(mesh.triangles.len(), 4);
        let area: f64 = mesh
            .triangles()
            .map(|[a, b, c]| (b - a).cross(c - a).z / 2.0)
            .sum();
        assert!((area - 3.0).abs() < 1e-12);
    }

    #[test]
    fn mirror_flips_faces() {
        let mut ps = PolySet {
            vertices: vec![DVec3::ZERO, DVec3::X, DVec3::Y],
            faces: vec![vec![0, 1, 2]],
        };
        ps.transform(&DMat4::from_scale(DVec3::new(-1.0, 1.0, 1.0)));
        assert_eq!(ps.faces[0], vec![2, 1, 0]);
        assert_eq!(ps.vertices[1], DVec3::new(-1.0, 0.0, 0.0));
    }
}
