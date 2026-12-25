//! Fast picking, for following the mouse on large meshes: bounding volume
//! hierarchies over the triangles of a mesh and over the edges found by
//! [`Topology`].

use glam::DVec3;

use crate::topology::Topology;
use crate::{Aabb, Mesh, RayHit, ray_triangle};

/// Items per leaf of the hierarchy.
const LEAF_SIZE: usize = 4;
/// Boxes are enlarged by this fraction of the size of the model, so that
/// rounding never makes the hierarchy miss a triangle the plain test hits.
const BOX_MARGIN: f64 = 1e-9;
/// Edges near the pointer examined for visibility, nearest first.
const MAX_EDGE_CANDIDATES: usize = 256;

/// What is under the pointer, as a ray in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickRay {
    pub origin: DVec3,
    /// Unit vector.
    pub direction: DVec3,
    /// How the size of one screen point grows along the ray: at parameter
    /// `t` it covers `point_size + point_growth * t` world units.
    /// Orthographic views have no growth, perspective ones only growth.
    pub point_size: f64,
    pub point_growth: f64,
}

struct Node {
    bounds: Aabb,
    /// Leaf: first item in `order`. Inner node: index of the second child
    /// (the first one follows its parent).
    first: u32,
    /// Number of items of a leaf, 0 for inner nodes.
    count: u32,
}

/// A bounding volume hierarchy over boxes.
struct Tree {
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl Tree {
    fn new(boxes: &[Aabb]) -> Self {
        let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
        let mut nodes = Vec::new();
        if !boxes.is_empty() {
            split(&mut nodes, boxes, &mut order, 0);
        }
        Self { nodes, order }
    }

    fn items(&self, leaf: &Node) -> &[u32] {
        &self.order[leaf.first as usize..(leaf.first + leaf.count) as usize]
    }
}

/// Appends the node of `order` (which starts at `offset` in the whole list)
/// and its descendants. Halving keeps the depth logarithmic.
fn split(nodes: &mut Vec<Node>, boxes: &[Aabb], order: &mut [u32], offset: u32) {
    let mut bounds = Aabb::EMPTY;
    let mut centers = Aabb::EMPTY;
    for &i in order.iter() {
        let item = &boxes[i as usize];
        bounds.include(item.min);
        bounds.include(item.max);
        centers.include(item.center());
    }
    let index = nodes.len();
    nodes.push(Node {
        bounds,
        first: offset,
        count: order.len() as u32,
    });
    if order.len() <= LEAF_SIZE {
        return;
    }
    let size = centers.size();
    let axis = if size.x >= size.y && size.x >= size.z {
        0
    } else if size.y >= size.z {
        1
    } else {
        2
    };
    let center = |i: u32| boxes[i as usize].center()[axis];
    let middle = order.len() / 2;
    order.select_nth_unstable_by(middle, |&a, &b| {
        center(a).total_cmp(&center(b)).then(a.cmp(&b))
    });
    let (left, right) = order.split_at_mut(middle);
    split(nodes, boxes, left, offset);
    let second = nodes.len() as u32;
    split(nodes, boxes, right, offset + middle as u32);
    nodes[index].first = second;
    nodes[index].count = 0;
}

fn grown(bounds: Aabb, margin: f64) -> Aabb {
    Aabb {
        min: bounds.min - DVec3::splat(margin),
        max: bounds.max + DVec3::splat(margin),
    }
}

/// Finds the triangle hit by a ray without testing them all. Valid only for
/// the mesh it was built from.
pub struct MeshIndex {
    bounds: Aabb,
    tree: Tree,
}

impl MeshIndex {
    pub fn new(mesh: &Mesh) -> Self {
        let bounds = mesh.bounds();
        let margin = BOX_MARGIN * model_scale(&bounds);
        let boxes: Vec<Aabb> = mesh
            .triangles()
            .map(|tri| {
                let mut item = Aabb::EMPTY;
                for p in tri {
                    item.include(p);
                }
                grown(item, margin)
            })
            .collect();
        Self {
            bounds,
            tree: Tree::new(&boxes),
        }
    }

    /// Same result as [`Mesh::raycast`].
    pub fn raycast(&self, mesh: &Mesh, origin: DVec3, direction: DVec3) -> Option<RayHit> {
        if direction == DVec3::ZERO || !self.bounds.hit_by_ray(origin, direction) {
            return None;
        }
        let mut best: Option<RayHit> = None;
        let mut stack = vec![(0u32, 0.0f64)];
        while let Some((index, near)) = stack.pop() {
            if best.is_some_and(|hit| near > hit.t * (1.0 + 1e-9)) {
                continue;
            }
            let node = &self.tree.nodes[index as usize];
            if node.count > 0 {
                for &item in self.tree.items(node) {
                    let triangle = item as usize;
                    let [a, b, c] = mesh.triangle(triangle);
                    // Among equal distances the first triangle wins, as when
                    // testing them in order.
                    if let Some(t) = ray_triangle(origin, direction, a, b, c)
                        && best
                            .is_none_or(|hit| t < hit.t || (t == hit.t && triangle < hit.triangle))
                    {
                        best = Some(RayHit { triangle, t });
                    }
                }
                continue;
            }
            let entry = |child: u32| {
                self.tree.nodes[child as usize]
                    .bounds
                    .ray_entry(origin, direction)
                    .map(|t| (child, t))
            };
            match (entry(index + 1), entry(node.first)) {
                (Some(a), Some(b)) => {
                    // The nearer child is visited first.
                    let (near, far) = if a.1 <= b.1 { (a, b) } else { (b, a) };
                    stack.push(far);
                    stack.push(near);
                }
                (Some(child), None) | (None, Some(child)) => stack.push(child),
                (None, None) => {}
            }
        }
        best
    }
}

/// Largest coordinate or dimension: what rounding errors are relative to.
pub(crate) fn model_scale(bounds: &Aabb) -> f64 {
    if bounds.is_empty() {
        return 0.0;
    }
    bounds
        .size()
        .length()
        .max(bounds.min.abs().max_element())
        .max(bounds.max.abs().max_element())
}

/// The edge under the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeHit {
    /// Index into [`Topology::edges`].
    pub edge: usize,
    /// The point of the edge nearest to the ray.
    pub point: DVec3,
    /// Distance from the pointer, in screen points.
    pub distance: f64,
}

/// Finds the edges near a ray. Valid only for the topology it was built
/// from.
pub struct EdgeIndex {
    /// Straight pieces of all the edges, with the edge they belong to.
    segments: Vec<(u32, [DVec3; 2])>,
    tree: Tree,
    /// How far in front of an edge a surface must be to hide it.
    margin: f64,
}

impl EdgeIndex {
    pub fn new(mesh: &Mesh, topology: &Topology) -> Self {
        let segments: Vec<(u32, [DVec3; 2])> = topology
            .edges()
            .iter()
            .enumerate()
            .flat_map(|(i, edge)| edge.segments().map(move |s| (i as u32, s)))
            .collect();
        let boxes: Vec<Aabb> = segments
            .iter()
            .map(|(_, [a, b])| Aabb {
                min: a.min(*b),
                max: a.max(*b),
            })
            .collect();
        Self {
            segments,
            tree: Tree::new(&boxes),
            margin: 1e-6 * model_scale(&mesh.bounds()),
        }
    }

    /// The nearest visible edge within `reach` screen points of the ray.
    /// `index` must be the index of the same `mesh`: it tells which edges
    /// are hidden by the model.
    pub fn pick(
        &self,
        mesh: &Mesh,
        index: &MeshIndex,
        ray: &PickRay,
        reach: f64,
    ) -> Option<EdgeHit> {
        let mut candidates = self.near(ray, reach);
        candidates.sort_unstable_by(|a, b| {
            a.0.distance
                .total_cmp(&b.0.distance)
                .then(a.1.total_cmp(&b.1))
        });
        candidates
            .into_iter()
            .take(MAX_EDGE_CANDIDATES)
            .find(|&(hit, t)| self.is_visible(mesh, index, ray, hit.point, t))
            .map(|(hit, _)| hit)
    }

    /// All the edge pieces within reach, with their ray parameter.
    fn near(&self, ray: &PickRay, reach: f64) -> Vec<(EdgeHit, f64)> {
        let radius = |t: f64| reach * (ray.point_size + ray.point_growth * t);
        let mut found = Vec::new();
        let mut stack = Vec::new();
        if !self.tree.nodes.is_empty() {
            stack.push(0u32);
        }
        while let Some(i) = stack.pop() {
            let node = &self.tree.nodes[i as usize];
            // The cone around the ray against the sphere around the box.
            let center = node.bounds.center() - ray.origin;
            let sphere = node.bounds.size().length() * 0.5;
            let along = center.dot(ray.direction);
            let farthest = along + sphere;
            if farthest <= 0.0
                || (center - ray.direction * along).length() > sphere + radius(farthest)
            {
                continue;
            }
            if node.count == 0 {
                stack.push(i + 1);
                stack.push(node.first);
                continue;
            }
            for &item in self.tree.items(node) {
                let (edge, segment) = self.segments[item as usize];
                let Some((point, t, distance)) = closest_to_ray(ray, segment) else {
                    continue;
                };
                let point_size = ray.point_size + ray.point_growth * t;
                if distance <= reach * point_size {
                    let hit = EdgeHit {
                        edge: edge as usize,
                        point,
                        distance: distance / point_size,
                    };
                    found.push((hit, t));
                }
            }
        }
        found
    }

    /// Whether nothing of the model is between the viewer and `point`, at
    /// parameter `t` along the ray.
    fn is_visible(
        &self,
        mesh: &Mesh,
        index: &MeshIndex,
        ray: &PickRay,
        point: DVec3,
        t: f64,
    ) -> bool {
        // The line of sight of the point itself: from the eye, or parallel to
        // the view when that is orthographic.
        let eye = if ray.point_growth == 0.0 {
            point - ray.direction * t
        } else {
            ray.origin
        };
        let sight = point - eye;
        let distance = sight.length();
        if distance <= self.margin {
            return true;
        }
        index
            .raycast(mesh, eye, sight / distance)
            .is_none_or(|hit| hit.t >= distance * (1.0 - 1e-6) - self.margin)
    }
}

/// The point of a segment nearest to the ray's line, with its ray parameter
/// and distance; `None` when it is behind the origin.
fn closest_to_ray(ray: &PickRay, [a, b]: [DVec3; 2]) -> Option<(DVec3, f64, f64)> {
    let across = |v: DVec3| v - ray.direction * v.dot(ray.direction);
    let (start, along) = (across(a - ray.origin), across(b - a));
    let squared = along.length_squared();
    let s = if squared > 0.0 {
        (-start.dot(along) / squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let point = a + (b - a) * s;
    let t = (point - ray.origin).dot(ray.direction);
    (t > 0.0).then(|| (point, t, across(point - ray.origin).length()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic generator (xorshift).
    struct Random(u64);

    impl Random {
        /// In `-1..1`.
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
        }

        fn point(&mut self) -> DVec3 {
            DVec3::new(self.next(), self.next(), self.next())
        }
    }

    /// A bumpy grid of `side * side * 2` triangles over -1..1.
    fn terrain(side: u32) -> Mesh {
        let at = |i: u32| f64::from(i) / f64::from(side) * 2.0 - 1.0;
        let mut mesh = Mesh::new();
        for y in 0..=side {
            for x in 0..=side {
                let (px, py) = (at(x), at(y));
                let z = 0.1 * (px * 9.0).sin() * (py * 7.0).cos();
                mesh.vertices.push(DVec3::new(px, py, z));
            }
        }
        let row = side + 1;
        for y in 0..side {
            for x in 0..side {
                let a = y * row + x;
                mesh.triangles.push([a, a + 1, a + row + 1]);
                mesh.triangles.push([a, a + row + 1, a + row]);
            }
        }
        mesh
    }

    fn cube() -> Mesh {
        let vertices = (0..8)
            .map(|i| DVec3::new(f64::from(i & 1), f64::from((i >> 1) & 1), f64::from(i >> 2)))
            .collect();
        let quads = [
            [0u32, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        Mesh {
            vertices,
            triangles: quads
                .iter()
                .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
                .collect(),
        }
    }

    #[test]
    fn index_gives_the_same_hits_as_testing_every_triangle() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        // Loose triangles in every direction, and a surface.
        let soup = Mesh::from_triangle_soup((0..400).map(|_| {
            let p = random.point();
            [p, p + random.point() * 0.3, p + random.point() * 0.3]
        }));
        for mesh in [soup, terrain(24), cube()] {
            let index = MeshIndex::new(&mesh);
            let mut hits = 0;
            for _ in 0..2000 {
                let (origin, target) = (random.point() * 4.0, random.point());
                let direction = target - origin;
                let expected = mesh.raycast(origin, direction);
                assert_eq!(index.raycast(&mesh, origin, direction), expected);
                hits += usize::from(expected.is_some());
            }
            assert!(hits > 100, "{hits}");
            // Rays through vertices and along the axes: ties and edges.
            for &vertex in &mesh.vertices {
                for direction in [DVec3::X, -DVec3::Y, -DVec3::Z] {
                    let origin = vertex - direction * 3.0;
                    assert_eq!(
                        index.raycast(&mesh, origin, direction),
                        mesh.raycast(origin, direction)
                    );
                }
            }
        }
    }

    #[test]
    fn empty_mesh_is_never_hit() {
        let mesh = Mesh::new();
        let index = MeshIndex::new(&mesh);
        assert!(index.raycast(&mesh, DVec3::ZERO, DVec3::X).is_none());
        let topology = Topology::new(&mesh, None);
        let ray = PickRay {
            origin: DVec3::ZERO,
            direction: DVec3::X,
            point_size: 1.0,
            point_growth: 0.0,
        };
        let edges = EdgeIndex::new(&mesh, &topology);
        assert!(edges.pick(&mesh, &index, &ray, 6.0).is_none());
    }

    #[test]
    fn nearest_visible_edge_is_picked() {
        let mesh = cube();
        let index = MeshIndex::new(&mesh);
        let topology = Topology::new(&mesh, None);
        let edges = EdgeIndex::new(&mesh, &topology);
        let from_above = |x: f64, y: f64| PickRay {
            origin: DVec3::new(x, y, 5.0),
            direction: -DVec3::Z,
            point_size: 0.01,
            point_growth: 0.0,
        };
        // 3 points inside the edge x = 1 of the top face. The bottom edge
        // is at the same distance, but hidden.
        let hit = edges
            .pick(&mesh, &index, &from_above(0.97, 0.5), 6.0)
            .expect("edge");
        assert!((hit.distance - 3.0).abs() < 1e-6, "{hit:?}");
        assert!(hit.point.abs_diff_eq(DVec3::new(1.0, 0.5, 1.0), 1e-9));
        // Also from outside the model.
        let hit = edges
            .pick(&mesh, &index, &from_above(1.02, 0.5), 6.0)
            .expect("edge");
        assert!((hit.point.z - 1.0).abs() < 1e-9, "{hit:?}");
        // Too far.
        assert!(
            edges
                .pick(&mesh, &index, &from_above(0.9, 0.5), 6.0)
                .is_none()
        );
    }

    #[test]
    fn edges_are_picked_in_perspective() {
        let mesh = cube();
        let index = MeshIndex::new(&mesh);
        let topology = Topology::new(&mesh, None);
        let edges = EdgeIndex::new(&mesh, &topology);
        let origin = DVec3::new(0.5, 0.5, 11.0);
        let ray = |target: DVec3| PickRay {
            origin,
            direction: (target - origin).normalize(),
            point_size: 0.0,
            point_growth: 0.001,
        };
        // One point is 0.01 units at the top face, 10 units away.
        let hit = edges
            .pick(&mesh, &index, &ray(DVec3::new(0.96, 0.5, 1.0)), 6.0)
            .expect("edge");
        assert!((hit.distance - 4.0).abs() < 0.05, "{hit:?}");
        assert!((hit.point.z - 1.0).abs() < 1e-9, "{hit:?}");
        // The bottom edges project inside the top face, hidden by it.
        let behind = DVec3::new(1.0, 0.5, 0.0);
        assert!(edges.pick(&mesh, &index, &ray(behind), 2.0).is_none());
    }

    /// `cargo test --release -p geometry -- --ignored --nocapture`
    #[test]
    #[ignore = "timing, meaningful in release only"]
    fn following_the_mouse_is_fast() {
        let mesh = terrain(500);
        assert_eq!(mesh.triangle_count(), 500_000);
        let started = std::time::Instant::now();
        let index = MeshIndex::new(&mesh);
        println!("triangle index: {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let topology = Topology::new(&mesh, None);
        println!(
            "topology: {:?}, {} faces, {} edges",
            started.elapsed(),
            topology.faces().len(),
            topology.edges().len()
        );
        let edges = EdgeIndex::new(&mesh, &topology);
        let mut random = Random(42);
        let started = std::time::Instant::now();
        const MOVES: u32 = 1000;
        for _ in 0..MOVES {
            let origin = DVec3::new(0.0, -3.0, 2.0);
            let ray = PickRay {
                origin,
                direction: (random.point() * DVec3::new(1.0, 1.0, 0.0) - origin).normalize(),
                point_size: 0.0,
                point_growth: 0.0006,
            };
            std::hint::black_box(index.raycast(&mesh, ray.origin, ray.direction));
            std::hint::black_box(edges.pick(&mesh, &index, &ray, 6.0));
        }
        let per_move = started.elapsed() / MOVES;
        println!("per move: {per_move:?}");
        assert!(per_move < std::time::Duration::from_millis(4));
    }
}
