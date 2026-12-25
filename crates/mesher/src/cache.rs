//! Results of the slow operations (3D `hull()` and `minkowski()`), kept to be
//! used again by identical copies in the same model and by later renders.
//!
//! The key describes the whole subtree of the operation: what each node is,
//! with all its numbers, and its children. It is not made from the meshes of
//! the operands, because the kernel remembers more about a solid than its
//! mesh shows (tolerance, which triangles were one face): equal subtrees are
//! computed by the same steps, so a kept result is exactly the one that would
//! be computed again, down to the triangles.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::{self, Write};
use std::hash::{DefaultHasher, Hasher};
use std::rc::Rc;

use geometry::csg::{Node, NodeKind};
use manifold::Manifold;

/// Triangles kept at most, all results together: in the order of 100 MB.
const MAX_TRIANGLES: usize = 1_000_000;

/// Identifies a subtree by its content (not by its place in the code).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key([u64; 2]);

impl Key {
    /// `None` when the geometry also depends on something else than the
    /// subtree: the content of an imported file.
    pub(crate) fn of(node: &Node) -> Option<Self> {
        let mut hashers = Hashers::new();
        hashers.node(node)?;
        Some(Self(hashers.0.map(|h| h.finish())))
    }
}

/// Two different 64-bit hashes of the same text: 128 bits make an accidental
/// collision practically impossible.
struct Hashers([DefaultHasher; 2]);

impl Hashers {
    fn new() -> Self {
        let mut hashers = [DefaultHasher::new(), DefaultHasher::new()];
        hashers[1].write_u8(1);
        Self(hashers)
    }

    fn node(&mut self, node: &Node) -> Option<()> {
        if matches!(
            node.kind,
            NodeKind::Import { .. } | NodeKind::Surface { .. }
        ) {
            return None;
        }
        // The debug text has every field, also those added in the future, and
        // tells apart all numbers (`{:?}` of an f64 is exact).
        write!(self, "{:?}(", node.kind).ok()?;
        // `%` children do not take part in the operation; `#` ones do.
        for child in node.children.iter().filter(|c| !c.modifiers.background) {
            self.node(child)?;
        }
        self.write_str(")").ok()
    }
}

impl Write for Hashers {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for hasher in &mut self.0 {
            hasher.write(s.as_bytes());
        }
        Ok(())
    }
}

struct Entry {
    solid: Manifold,
    triangles: usize,
    /// Value of [`Entries::clock`] when last used.
    used: u64,
}

#[derive(Default)]
struct Entries {
    by_key: HashMap<Key, Entry>,
    triangles: usize,
    clock: u64,
    hits: u64,
}

/// Results reusable across renders, see [`crate::RenderOptions::cache`].
/// Clones share the same content. The results used least recently are dropped
/// when there are too many.
#[derive(Clone, Default)]
pub struct MeshCache {
    entries: Rc<RefCell<Entries>>,
}

impl fmt::Debug for MeshCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let entries = self.entries.borrow();
        f.debug_struct("MeshCache")
            .field("len", &entries.by_key.len())
            .field("triangles", &entries.triangles)
            .field("hits", &entries.hits)
            .finish()
    }
}

impl MeshCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of results kept.
    pub fn len(&self) -> usize {
        self.entries.borrow().by_key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many times a kept result was used so far.
    pub fn hits(&self) -> u64 {
        self.entries.borrow().hits
    }

    pub(crate) fn get(&self, key: Key) -> Option<Manifold> {
        let mut entries = self.entries.borrow_mut();
        let entries = &mut *entries;
        let entry = entries.by_key.get_mut(&key)?;
        entries.clock += 1;
        entries.hits += 1;
        entry.used = entries.clock;
        Some(entry.solid.clone())
    }

    pub(crate) fn insert(&self, key: Key, solid: &Manifold) {
        self.insert_within(key, solid, MAX_TRIANGLES);
    }

    fn insert_within(&self, key: Key, solid: &Manifold, max_triangles: usize) {
        let triangles = solid.num_tri();
        if triangles > max_triangles {
            return;
        }
        let mut entries = self.entries.borrow_mut();
        let entries = &mut *entries;
        entries.clock += 1;
        let entry = Entry {
            solid: solid.clone(),
            triangles,
            used: entries.clock,
        };
        entries.triangles += triangles;
        if let Some(old) = entries.by_key.insert(key, entry) {
            entries.triangles -= old.triangles;
        }
        if entries.triangles <= max_triangles {
            return;
        }
        let mut by_age: Vec<(u64, Key)> =
            entries.by_key.iter().map(|(k, e)| (e.used, *k)).collect();
        by_age.sort_unstable_by_key(|(used, _)| *used);
        // Some room is made, not to sort again at every insertion.
        for (_, key) in by_age {
            if entries.triangles <= max_triangles / 4 * 3 || entries.by_key.len() == 1 {
                break;
            }
            if let Some(old) = entries.by_key.remove(&key) {
                entries.triangles -= old.triangles;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::csg::SourceRef;
    use geometry::glam::DVec3;

    fn cube(size: f64) -> Node {
        let kind = NodeKind::Cube {
            size: DVec3::splat(size),
            center: false,
        };
        Node::new(kind, Vec::new())
    }

    fn hull(children: Vec<Node>) -> Node {
        Node::new(NodeKind::Hull, children)
    }

    #[test]
    fn key_is_the_content_of_the_subtree() {
        let key = |node: &Node| Key::of(node).expect("key");
        let two = hull(vec![cube(1.0), cube(2.0)]);
        // The place in the code does not count.
        let source = SourceRef {
            file: 3,
            start: 5,
            end: 9,
        };
        let elsewhere = hull(vec![cube(1.0).with_source(source), cube(2.0)]).with_source(source);
        assert_eq!(key(&two), key(&elsewhere));
        // Numbers, order, nesting and operation do.
        let next = f64::from_bits(2.0_f64.to_bits() + 1);
        for other in [
            hull(vec![cube(1.0), cube(next)]),
            hull(vec![cube(2.0), cube(1.0)]),
            hull(vec![hull(vec![cube(1.0)]), cube(2.0)]),
            hull(vec![hull(vec![cube(1.0), cube(2.0)])]),
            Node::new(NodeKind::Union, vec![cube(1.0), cube(2.0)]),
        ] {
            assert_ne!(key(&two), key(&other), "{other:?}");
        }
        // `%` children are not part of the operation.
        let mut ghost = cube(7.0);
        ghost.modifiers.background = true;
        assert_eq!(key(&two), key(&hull(vec![cube(1.0), ghost, cube(2.0)])));
        let mut shown = cube(2.0);
        shown.modifiers.highlight = true;
        assert_eq!(key(&two), key(&hull(vec![cube(1.0), shown])));
    }

    #[test]
    fn files_are_not_kept() {
        let surface = NodeKind::Surface {
            file: "a.dat".into(),
            center: false,
            invert: false,
            convexity: 1.0,
            timestamp: 0,
        };
        let nested = hull(vec![cube(1.0), hull(vec![Node::new(surface, Vec::new())])]);
        assert_eq!(Key::of(&nested), None);
    }

    #[test]
    fn least_recently_used_results_are_dropped() {
        let cache = MeshCache::new();
        let solid = Manifold::cube(DVec3::ONE, false);
        assert_eq!(solid.num_tri(), 12);
        let key = |n: u64| Key([n, 0]);
        for n in 0..4 {
            cache.insert_within(key(n), &solid, 48);
        }
        assert_eq!(cache.len(), 4);
        assert!(cache.get(key(0)).is_some());
        cache.insert_within(key(4), &solid, 48);
        // 1 and 2 were the oldest; 36 triangles are left.
        for (n, kept) in [(0, true), (1, false), (2, false), (3, true), (4, true)] {
            assert_eq!(cache.get(key(n)).is_some(), kept, "{n}");
        }
        // The same key again does not count twice; too large ones never enter.
        cache.insert_within(key(4), &solid, 48);
        assert_eq!(cache.entries.borrow().triangles, 36);
        cache.insert_within(key(5), &solid, 11);
        assert_eq!(cache.len(), 3);
    }
}
