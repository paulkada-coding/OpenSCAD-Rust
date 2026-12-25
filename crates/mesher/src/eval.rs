//! Walks the CSG tree and combines child geometry like OpenSCAD's
//! geometry evaluator.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use geometry::csg::{Node, NodeKind, OffsetKind, SourceRef};
use geometry::glam::{DAffine3, DMat4, DVec2, DVec3};
use geometry::instance::{Drawing, DrawingShape, Instance, InstanceShape, Occurrence};
use manifold::clipper::Join;
use manifold::{FillRule, Manifold, OpType};

use crate::cache::{Key, MeshCache};
use crate::extrude::{self, LinearParams, RotateParams};
use crate::flat::Piece;
use crate::fragments::{cos_degrees, fragments};
use crate::planar::{self, Planar};
use crate::polyset::PolySet;
use crate::{Diagnostic, Level, Place, RenderError, RenderOptions, primitives};

/// Geometry of a subtree.
#[derive(Debug, Clone, Default)]
pub enum Geom {
    #[default]
    Empty,
    /// Exact primitive tessellation, not yet in the kernel; `instance` is
    /// an index into [`Evaluator::instances`].
    Poly {
        ps: PolySet,
        instance: Option<u32>,
    },
    Solid(Manifold),
    Planar(Planar),
}

impl Geom {
    fn dim(&self) -> Option<u8> {
        match self {
            Self::Empty => None,
            Self::Poly { .. } | Self::Solid(_) => Some(3),
            Self::Planar(_) => Some(2),
        }
    }

    pub fn transform(self, m: &DMat4) -> Self {
        match self {
            Self::Empty => Self::Empty,
            Self::Poly { mut ps, instance } => {
                ps.transform(m);
                Self::Poly { ps, instance }
            }
            Self::Solid(s) => {
                if !m.is_finite() || m.determinant() == 0.0 {
                    return Self::Empty;
                }
                Self::Solid(s.transform(&DAffine3::from_mat4(*m)))
            }
            Self::Planar(mut p) => {
                p.transform(m);
                if p.is_empty() {
                    Self::Empty
                } else {
                    Self::Planar(p)
                }
            }
        }
    }
}

pub struct Evaluator<'a> {
    options: &'a RenderOptions,
    cache: MeshCache,
    files: &'a [std::path::PathBuf],
    pub diagnostics: Vec<Diagnostic>,
    /// Files named by `import()` and `surface()`.
    pub imported_files: Vec<PathBuf>,
    /// Imports already evaluated, to report their problems once.
    imported: HashSet<String>,
    pub sources: Vec<SourceRef>,
    /// Parallel to `sources`: the chain of nodes that produced each one,
    /// outermost first, ending with the source itself.
    pub source_paths: Vec<Vec<SourceRef>>,
    /// Parallel to `sources`: the color of the outermost `color()` around
    /// each one, as given (possibly invalid), when there is one.
    pub source_colors: Vec<Option<[f64; 4]>>,
    /// (chain, color bits) -> index into `sources`.
    source_index: HashMap<(Vec<SourceRef>, Option<[u64; 4]>), u32>,
    /// Color of the outermost `color()` around the node being evaluated.
    color: Option<[f64; 4]>,
    /// Sources of the node being evaluated and of its ancestors.
    path: Vec<SourceRef>,
    /// Every statement evaluated so far, once per evaluation.
    pub occurrences: Vec<Occurrence>,
    /// Index of the innermost statement being evaluated.
    occurrence: Option<u32>,
    /// Every object evaluated so far, one per copy.
    pub instances: Vec<Instance>,
    /// The 2D objects among them, those that make up the 2D result so far.
    pub pieces: Vec<Piece>,
    /// Every `square()`, `circle()` and `polygon()` evaluated so far.
    pub drawings: Vec<Drawing>,
    /// Inside an extrusion: 2D objects are only a part of it.
    swept: bool,
    /// Kernel original ID -> index into `instances`.
    pub original_instances: HashMap<u32, u32>,
    /// World transform of the node being evaluated.
    world: DMat4,
    /// Transform given to new instances. Like `world`, but it starts again
    /// from the identity inside a `resize()`, whose scaling is known only
    /// after its children: the instances and occurrences are completed then.
    placement: DMat4,
    /// Whether the node being evaluated is taken away from the model.
    subtracted: bool,
    /// `#` subtrees, already in world coordinates.
    pub highlighted: Vec<Geom>,
    /// `%` subtrees with their world transform, rendered at the end.
    pub background: Vec<(Node, DMat4)>,
    /// Inside a `%` subtree, `#` is not collected again.
    in_background: bool,
    /// Sources of the geometries last returned by `eval_children`, for the
    /// warnings of the operation that consumes them.
    child_sources: Vec<Option<SourceRef>>,
}

type Result<T> = std::result::Result<T, RenderError>;

impl<'a> Evaluator<'a> {
    pub fn new(options: &'a RenderOptions, files: &'a [std::path::PathBuf]) -> Self {
        Self {
            options,
            cache: options.cache.clone().unwrap_or_default(),
            files,
            diagnostics: Vec::new(),
            imported_files: Vec::new(),
            imported: HashSet::new(),
            sources: Vec::new(),
            source_paths: Vec::new(),
            source_colors: Vec::new(),
            source_index: HashMap::new(),
            color: None,
            path: Vec::new(),
            occurrences: Vec::new(),
            occurrence: None,
            instances: Vec::new(),
            pieces: Vec::new(),
            drawings: Vec::new(),
            swept: false,
            original_instances: HashMap::new(),
            world: DMat4::IDENTITY,
            placement: DMat4::IDENTITY,
            subtracted: false,
            highlighted: Vec::new(),
            background: Vec::new(),
            in_background: false,
            child_sources: Vec::new(),
        }
    }

    /// Evaluates a subtree marked `%` for display only.
    pub fn eval_background(&mut self, node: &Node, world: DMat4) -> Result<Geom> {
        let saved = (self.world, self.placement, self.in_background);
        self.world = world;
        self.placement = affine(world);
        self.in_background = true;
        let g = self.eval(node);
        (self.world, self.placement, self.in_background) = saved;
        Ok(g?.transform(&world))
    }

    /// Source file paths indexed by `SourceRef::file`.
    pub fn files(&self) -> &[std::path::PathBuf] {
        self.files
    }

    pub fn warn(&mut self, text: impl Into<String>, source: Option<SourceRef>) {
        self.diagnose(Level::Warning, text, source, Place::File);
    }

    pub fn error(&mut self, text: impl Into<String>, source: Option<SourceRef>) {
        self.diagnose(Level::Error, text, source, Place::File);
    }

    /// Whether no identical `import()` was evaluated before.
    pub fn first_import(&mut self, node: &Node) -> bool {
        self.imported.insert(format!("{:?}", node.kind))
    }

    pub fn diagnose(
        &mut self,
        level: Level,
        text: impl Into<String>,
        source: Option<SourceRef>,
        place: Place,
    ) {
        self.diagnostics.push(Diagnostic {
            level,
            text: text.into(),
            source,
            place,
        });
    }

    fn check_cancel(&self) -> Result<()> {
        match &self.options.cancel {
            Some(flag) if flag.load(Ordering::Relaxed) => Err(RenderError::Cancelled),
            _ => Ok(()),
        }
    }

    /// Index into `sources` of `source` reached through the current chain
    /// of nodes: the same code reached through different module calls gets
    /// different entries, so a picked triangle can show the whole chain.
    /// The same chain under different colors (a `color()` inside a loop)
    /// also gets different entries.
    fn source_id(&mut self, source: Option<SourceRef>) -> Option<u32> {
        let source = source?;
        let mut path = self.path.clone();
        if path.last() != Some(&source) {
            path.push(source);
        }
        let color = self.color;
        let key = (path, color.map(|c| c.map(f64::to_bits)));
        let next = self.sources.len() as u32;
        Some(
            *self
                .source_index
                .entry(key)
                .or_insert_with_key(|(path, _)| {
                    self.sources.push(source);
                    self.source_paths.push(path.clone());
                    self.source_colors.push(color);
                    next
                }),
        )
    }

    /// Records a new object made by the code at `source`, placed where the
    /// node being evaluated is. Returns its index into `instances`.
    fn instance_id(&mut self, source: Option<SourceRef>, shape: InstanceShape) -> Option<u32> {
        let source = self.source_id(source)?;
        let id = self.instances.len() as u32;
        self.instances.push(Instance {
            source,
            placement: self.placement,
            shape,
            subtracted: self.subtracted,
            occurrence: self.occurrence.unwrap_or(u32::MAX),
            resized: false,
        });
        Some(id)
    }

    /// Records a 2D object made by the code at `source`. It takes the place of
    /// the pieces from `first` on, which it was made from.
    fn piece(&mut self, g: Geom, source: Option<SourceRef>, first: usize) -> Geom {
        if self.swept {
            return g;
        }
        self.pieces.truncate(first);
        if let Geom::Planar(region) = &g
            && let Some(instance) = self.instance_id(source, InstanceShape::Other)
        {
            self.pieces.push(Piece {
                instance,
                region: region.clone(),
            });
        }
        g
    }

    /// Records a 2D shape with its numbers, and the object it makes.
    fn drawing(&mut self, g: Geom, source: Option<SourceRef>, shape: DrawingShape) -> Geom {
        if let Some(occurrence) = self.occurrence {
            self.drawings.push(Drawing {
                occurrence,
                placement: self.placement,
                shape,
                resized: false,
            });
        }
        self.piece(g, source, self.pieces.len())
    }

    /// Tags a kernel solid computed for `node` from its children as an
    /// original mesh, so that its triangles can be traced back to the node.
    /// The children's shapes no longer describe it.
    fn tag(&mut self, m: Manifold, source: Option<SourceRef>) -> Manifold {
        match self.instance_id(source, InstanceShape::Other) {
            Some(id) => self.trace(m, id),
            None => m,
        }
    }

    /// Gives a kernel solid a fresh original ID, traced back to an instance.
    fn trace(&mut self, m: Manifold, instance: u32) -> Manifold {
        let m = m.as_original();
        let original = m.original_id();
        if original >= 0 {
            self.original_instances.insert(original as u32, instance);
        }
        m
    }

    /// Kernel solid of a 3D geometry; `None` for empty or failed input.
    pub fn kernel_solid(&mut self, g: Geom) -> Option<Manifold> {
        match g {
            Geom::Solid(m) => Some(m),
            Geom::Poly { ps, instance } => {
                let mesh = ps.triangulate();
                let m = match Manifold::from_mesh(&mesh) {
                    Ok(m) => m,
                    Err(_) => match Manifold::from_mesh_merged(&mesh) {
                        Ok(m) => m,
                        Err(err) => {
                            self.warn(
                                format!(
                                    "PolySet -> Manifold conversion failed: {}\nTrying to repair and reconstruct mesh..",
                                    error_name(err)
                                ),
                                None,
                            );
                            let repaired = (err == manifold::Error::NotManifold)
                                .then(|| crate::polyset::repair_closed_orientation(&mesh))
                                .flatten()
                                .and_then(|r| Manifold::from_mesh_merged(&r).ok());
                            if let Some(m) = repaired {
                                m
                            } else {
                                self.error("[manifold] Input mesh is not closed!", None);
                                self.error(
                                    format!(
                                        "[manifold] Surface_mesh -> Manifold conversion failed: {}",
                                        error_name(err)
                                    ),
                                    None,
                                );
                                return None;
                            }
                        }
                    },
                };
                Some(match instance {
                    Some(id) => self.trace(m, id),
                    None => m,
                })
            }
            Geom::Empty | Geom::Planar(_) => None,
        }
    }

    pub fn eval(&mut self, node: &Node) -> Result<Geom> {
        self.check_cancel()?;
        // Nodes that share a span (a module call and its body's group)
        // count once in the chain.
        let pushed = node
            .source
            .filter(|s| self.path.last() != Some(s))
            .inspect(|s| self.path.push(*s))
            .is_some();
        let outer = self.occurrence;
        if let Some(source) = node.source.filter(|_| pushed) {
            self.occurrence = Some(self.occurrences.len() as u32);
            self.occurrences.push(Occurrence {
                source,
                parent: outer,
                placement: self.placement,
            });
        }
        let result = self.eval_node(node);
        self.occurrence = outer;
        if pushed {
            self.path.pop();
        }
        result
    }

    fn eval_node(&mut self, node: &Node) -> Result<Geom> {
        let src = node.source;
        Ok(match &node.kind {
            NodeKind::Group { .. } | NodeKind::Union => {
                let children = self.eval_children(&node.children)?;
                self.union(children, src)
            }
            NodeKind::Color { rgba } => {
                // Observed (3MF export): the outermost color() wins, even an
                // invalid one (`color("nonsense") color("red")` is invalid).
                let saved = self.color;
                self.color = saved.or(Some(*rgba));
                let children = self.eval_children(&node.children);
                self.color = saved;
                self.union(children?, src)
            }
            NodeKind::Render { .. } => {
                let children = self.eval_children(&node.children)?;
                match self.union(children, src) {
                    g @ Geom::Poly { .. } => match self.kernel_solid(g) {
                        Some(m) => Geom::Solid(m),
                        None => Geom::Empty,
                    },
                    g => g,
                }
            }
            NodeKind::Difference => {
                let children = self.eval_operands(&node.children, true)?;
                self.difference(children, src)
            }
            NodeKind::Intersection => {
                let children = self.eval_children(&node.children)?;
                self.intersection(children, src)
            }
            NodeKind::Multmatrix(m) => {
                let saved = (self.world, self.placement);
                self.world *= *m;
                self.placement *= affine(*m);
                let children = self.eval_children(&node.children);
                (self.world, self.placement) = saved;
                let g = self.union(children?, src);
                g.transform(m)
            }
            NodeKind::Hull => {
                let first = self.pieces.len();
                let children = self.eval_children(&node.children)?;
                let g = self.hull(children, node)?;
                self.piece(g, src, first)
            }
            NodeKind::Minkowski { .. } => {
                let first = self.pieces.len();
                let children = self.eval_children(&node.children)?;
                let g = self.minkowski(children, node)?;
                self.piece(g, src, first)
            }
            NodeKind::Resize { size, auto, .. } => {
                let first = self.instances.len();
                let first_occurrence = self.occurrences.len();
                let first_drawing = self.drawings.len();
                let saved = std::mem::replace(&mut self.placement, DMat4::IDENTITY);
                let children = self.eval_children(&node.children);
                self.placement = saved;
                let g = self.union(children?, src);
                let m = DMat4::from_scale(resize_scale(&g, *size, *auto));
                let resized = size.max_element() > 0.0;
                for instance in &mut self.instances[first..] {
                    instance.placement = saved * m * instance.placement;
                    instance.resized |= resized;
                }
                for drawing in &mut self.drawings[first_drawing..] {
                    drawing.placement = saved * m * drawing.placement;
                    drawing.resized |= resized;
                }
                for occurrence in &mut self.occurrences[first_occurrence..] {
                    occurrence.placement = saved * m * occurrence.placement;
                }
                g.transform(&m)
            }
            NodeKind::Fill => {
                let first = self.pieces.len();
                let g = match self.planar_children(node)? {
                    Some(p) => planar_geom(p.without_holes()),
                    None => Geom::Empty,
                };
                self.piece(g, src, first)
            }
            NodeKind::Offset { kind, tessellation } => {
                let first = self.pieces.len();
                let g = match self.planar_children(node)? {
                    Some(p) => {
                        let out = match kind {
                            OffsetKind::Radius(r) => {
                                if *r == 0.0 {
                                    p
                                } else {
                                    let n = fragments(r.abs(), tessellation);
                                    let tol = r.abs() * (1.0 - cos_degrees(180.0 / f64::from(n)));
                                    planar::offset(&p, *r, Join::Round, tol)
                                }
                            }
                            OffsetKind::Delta { delta, chamfer } => {
                                let join = if *chamfer { Join::Square } else { Join::Miter };
                                planar::offset(&p, *delta, join, 0.0)
                            }
                        };
                        planar_geom(out)
                    }
                    None => Geom::Empty,
                };
                self.piece(g, src, first)
            }
            NodeKind::Projection { cut, .. } => {
                let first = self.pieces.len();
                let children = self.eval_children(&node.children)?;
                let g = self.union_dim(children, src, Some(3));
                let g = match self.kernel_solid(g) {
                    Some(m) => {
                        let cs = if *cut { m.slice(0.0) } else { m.project() };
                        planar_geom(Planar::from_contours(&cs.to_polygons(), FillRule::Positive))
                    }
                    None => Geom::Empty,
                };
                self.piece(g, src, first)
            }
            NodeKind::LinearExtrude {
                height,
                direction,
                center,
                twist,
                slices,
                segments,
                scale,
                tessellation,
                ..
            } => match self.swept_children(node)? {
                Some(p) => {
                    let params = LinearParams {
                        height: *height,
                        direction: *direction,
                        center: *center,
                        twist: *twist,
                        slices: *slices,
                        segments: *segments,
                        scale: *scale,
                        tessellation: *tessellation,
                    };
                    let shape = InstanceShape::LinearExtrude {
                        height: params.height,
                        direction: extrude::linear_direction(params.direction),
                        center: params.center,
                        twist: params.twist,
                        scale: params.scale.max(DVec2::ZERO),
                    };
                    self.poly(extrude::linear_extrude(&p, &params), src, shape)
                }
                None => Geom::Empty,
            },
            NodeKind::RotateExtrude {
                angle,
                start,
                tessellation,
                ..
            } => match self.swept_children(node)? {
                Some(p) => {
                    let params = RotateParams {
                        angle: *angle,
                        start: *start,
                        tessellation: *tessellation,
                    };
                    match extrude::rotate_extrude(&p, &params) {
                        Ok(ps) => {
                            let shape = InstanceShape::RotateExtrude {
                                angle: params.angle.clamp(-360.0, 360.0),
                                start: params.start,
                            };
                            self.poly(ps, src, shape)
                        }
                        Err(e) => {
                            self.error(e.message(), src);
                            Geom::Empty
                        }
                    }
                }
                None => Geom::Empty,
            },
            NodeKind::Cube { size, center } => self.poly(
                primitives::cube(*size, *center),
                src,
                InstanceShape::Cube {
                    size: *size,
                    center: *center,
                },
            ),
            NodeKind::Sphere {
                r,
                octa,
                tessellation,
            } => self.poly(
                primitives::sphere(*r, *octa, tessellation),
                src,
                InstanceShape::Sphere { r: *r },
            ),
            NodeKind::Cylinder {
                h,
                r1,
                r2,
                center,
                tessellation,
            } => self.poly(
                primitives::cylinder(*h, *r1, *r2, *center, tessellation),
                src,
                InstanceShape::Cylinder {
                    h: *h,
                    r1: *r1,
                    r2: *r2,
                    center: *center,
                },
            ),
            NodeKind::Polyhedron { points, faces, .. } => {
                let r = primitives::polyhedron(points, faces);
                for w in r.warnings {
                    self.warn(w, src);
                }
                self.poly(Some(r.polyset), src, InstanceShape::Other)
            }
            NodeKind::Square { size, center } => {
                let g = primitives::square(*size, *center).map_or(Geom::Empty, Geom::Planar);
                let shape = DrawingShape::Square {
                    size: *size,
                    center: *center,
                };
                self.drawing(g, src, shape)
            }
            NodeKind::Circle { r, tessellation } => {
                let g = primitives::circle(*r, tessellation).map_or(Geom::Empty, Geom::Planar);
                self.drawing(g, src, DrawingShape::Circle { r: *r })
            }
            NodeKind::Polygon { points, paths, .. } => {
                let g = planar_geom(primitives::polygon(points, paths.as_deref()));
                let shape = DrawingShape::Polygon {
                    points: points.clone(),
                    paths: paths.clone(),
                };
                self.drawing(g, src, shape)
            }
            NodeKind::Text { .. } => {
                let g = crate::text::text(self, node);
                self.piece(g, src, self.pieces.len())
            }
            NodeKind::Import { .. } => {
                let g = crate::import::import(self, node);
                self.piece(g, src, self.pieces.len())
            }
            NodeKind::Surface { .. } => crate::import::surface(self, node),
            NodeKind::Other { name, .. } => {
                self.warn(format!("{name}() is not supported yet, ignored"), src);
                Geom::Empty
            }
        })
    }

    /// Wraps a primitive mesh, remembering where it came from and what it is.
    pub fn poly(
        &mut self,
        ps: Option<PolySet>,
        source: Option<SourceRef>,
        shape: InstanceShape,
    ) -> Geom {
        match ps {
            Some(ps) if !ps.is_empty() => Geom::Poly {
                ps,
                instance: self.instance_id(source, shape),
            },
            _ => Geom::Empty,
        }
    }

    /// The implicit union of the program's top-level nodes.
    pub fn eval_top(&mut self, nodes: &[Node]) -> Result<Geom> {
        let children = self.eval_children(nodes)?;
        Ok(self.union(children, None))
    }

    /// Evaluates the children of a node, setting aside `%` subtrees and
    /// collecting `#` ones.
    fn eval_children(&mut self, children: &[Node]) -> Result<Vec<Geom>> {
        self.eval_operands(children, false)
    }

    /// Like `eval_children`; in a `difference`, the children after the first
    /// are marked as subtracted.
    fn eval_operands(&mut self, children: &[Node], difference: bool) -> Result<Vec<Geom>> {
        let mut out = Vec::with_capacity(children.len());
        let mut sources = Vec::with_capacity(children.len());
        for child in children {
            if child.modifiers.background {
                if !self.in_background {
                    self.background.push((child.clone(), self.world));
                }
                continue;
            }
            let saved = self.subtracted;
            // Subtracting from something subtracted adds to the model.
            self.subtracted = saved ^ (difference && !out.is_empty());
            let g = self.eval(child);
            self.subtracted = saved;
            let g = g?;
            if child.modifiers.highlight && !self.in_background && !matches!(g, Geom::Empty) {
                self.highlighted.push(g.clone().transform(&self.world));
            }
            out.push(g);
            sources.push(child.source);
        }
        self.child_sources = sources;
        Ok(out)
    }

    /// The 2D children of an extrusion.
    fn swept_children(&mut self, node: &Node) -> Result<Option<Planar>> {
        let saved = std::mem::replace(&mut self.swept, true);
        let children = self.planar_children(node);
        self.swept = saved;
        children
    }

    /// 2D union of the children of a 2D operation (3D children are ignored
    /// with OpenSCAD's warnings).
    fn planar_children(&mut self, node: &Node) -> Result<Option<Planar>> {
        let children = self.eval_children(&node.children)?;
        Ok(match self.union_dim(children, node.source, Some(2)) {
            Geom::Planar(p) => Some(p),
            _ => None,
        })
    }

    /// Drops children whose dimension differs from the operation's (the
    /// first non-empty child, or `want`), with OpenSCAD's warnings.
    fn filter_dim(
        &mut self,
        children: Vec<Geom>,
        source: Option<SourceRef>,
        want: Option<u8>,
    ) -> Vec<Geom> {
        // Warnings point at the ignored child, like OpenSCAD.
        let sources = std::mem::take(&mut self.child_sources);
        let children: Vec<(Geom, Option<SourceRef>)> = children
            .into_iter()
            .enumerate()
            .map(|(i, g)| (g, sources.get(i).copied().flatten().or(source)))
            .filter(|(g, _)| g.dim().is_some())
            .collect();
        let Some(dim) = want.or_else(|| children.first().and_then(|(g, _)| g.dim())) else {
            return children.into_iter().map(|(g, _)| g).collect();
        };
        let mut mixed = false;
        let mut out = Vec::with_capacity(children.len());
        for (g, source) in children {
            if g.dim() == Some(dim) {
                out.push(g);
                continue;
            }
            if want.is_none() && !mixed {
                mixed = true;
                self.warn("Mixing 2D and 3D objects is not supported", source);
            }
            if dim == 3 {
                self.warn("Ignoring 2D child object for 3D operation", source);
            } else {
                self.warn("Ignoring 3D child object for 2D operation", source);
            }
        }
        out
    }

    pub fn union(&mut self, children: Vec<Geom>, source: Option<SourceRef>) -> Geom {
        self.union_dim(children, source, None)
    }

    fn union_dim(
        &mut self,
        children: Vec<Geom>,
        source: Option<SourceRef>,
        want: Option<u8>,
    ) -> Geom {
        let mut children = self.filter_dim(children, source, want);
        match children.len() {
            0 => Geom::Empty,
            1 => children.pop().unwrap_or_default(),
            _ => {
                if children[0].dim() == Some(2) {
                    let items: Vec<Planar> = children.into_iter().filter_map(into_planar).collect();
                    planar_geom(planar::union(&items))
                } else {
                    let solids: Vec<Manifold> = children
                        .into_iter()
                        .filter_map(|g| self.kernel_solid(g))
                        .collect();
                    solid_geom(Manifold::batch_union(&solids))
                }
            }
        }
    }

    fn difference(&mut self, children: Vec<Geom>, source: Option<SourceRef>) -> Geom {
        // The first child decides; an empty first child empties the result.
        if children.first().is_none_or(|g| g.dim().is_none()) {
            return Geom::Empty;
        }
        // Observed (OpenSCAD Nightly): `difference()` with >1 child forces the
        // first 3D child through Manifold even when remaining children are
        // empty or dimension-ignored; only a sole child stays a PolySet.
        let had_subtrahends = children.len() > 1;
        let mut children = self.filter_dim(children, source, None);
        if children[0].dim() == Some(2) {
            if children.len() == 1 {
                return children.pop().unwrap_or_default();
            }
            let mut items: Vec<Planar> = children.into_iter().filter_map(into_planar).collect();
            let first = items.remove(0);
            planar_geom(planar::difference(&first, &items))
        } else {
            if !had_subtrahends {
                return children.pop().unwrap_or_default();
            }
            let mut iter = children.into_iter();
            let Some(first) = iter.next().and_then(|g| self.kernel_solid(g)) else {
                return Geom::Empty;
            };
            let mut solids = vec![first];
            solids.extend(iter.filter_map(|g| self.kernel_solid(g)));
            if solids.len() == 1 {
                return Geom::Solid(solids.pop().unwrap());
            }
            solid_geom(Manifold::batch_boolean(&solids, OpType::Subtract))
        }
    }

    fn intersection(&mut self, children: Vec<Geom>, source: Option<SourceRef>) -> Geom {
        if children.iter().any(|g| g.dim().is_none()) {
            return Geom::Empty;
        }
        let mut children = self.filter_dim(children, source, None);
        match children.len() {
            0 => Geom::Empty,
            1 => children.pop().unwrap_or_default(),
            _ if children[0].dim() == Some(2) => {
                let items: Vec<Planar> = children.into_iter().filter_map(into_planar).collect();
                planar_geom(planar::intersection(&items))
            }
            _ => {
                let solids: Vec<Manifold> = children
                    .into_iter()
                    .filter_map(|g| self.kernel_solid(g))
                    .collect();
                solid_geom(Manifold::batch_boolean(&solids, OpType::Intersect))
            }
        }
    }

    /// The 3D result of `node`, a slow operation: one kept from an identical
    /// subtree, or else what `compute` gives. It has no provenance yet: every
    /// copy gets its own when it is tagged.
    fn cached(
        &mut self,
        node: &Node,
        compute: impl FnOnce(&mut Self) -> Result<Geom>,
    ) -> Result<Geom> {
        let key = Key::of(node);
        if let Some(solid) = key.and_then(|key| self.cache.get(key)) {
            return Ok(Geom::Solid(solid));
        }
        let messages = self.diagnostics.len();
        let g = compute(self)?;
        // Results that came with messages are computed again, to repeat them.
        if let (Some(key), Geom::Solid(solid)) = (key, &g)
            && self.diagnostics.len() == messages
        {
            self.cache.insert(key, solid);
        }
        Ok(g)
    }

    /// Gives the result of an operation its provenance, see [`Self::tag`].
    fn tag_geom(&mut self, g: Geom, source: Option<SourceRef>) -> Geom {
        match g {
            Geom::Solid(m) => Geom::Solid(self.tag(m, source)),
            g => g,
        }
    }

    fn hull(&mut self, children: Vec<Geom>, node: &Node) -> Result<Geom> {
        let children = self.filter_dim(children, node.source, None);
        Ok(match children.first().and_then(Geom::dim) {
            None => Geom::Empty,
            Some(2) => {
                let points: Vec<DVec2> = children
                    .iter()
                    .filter_map(|g| match g {
                        Geom::Planar(p) => Some(p.contours.iter().flatten().copied()),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                let hull = convex_hull_2d(&points);
                if hull.len() < 3 {
                    Geom::Empty
                } else {
                    Geom::Planar(Planar::new(vec![hull]))
                }
            }
            Some(_) => {
                let g = self.cached(node, |_| {
                    let mut points = Vec::new();
                    for g in children {
                        match g {
                            Geom::Poly { ps, .. } => points.extend(ps.vertices),
                            Geom::Solid(m) => points.extend(m.to_mesh().vertices),
                            _ => {}
                        }
                    }
                    let hull = Manifold::hull_of_points(&points);
                    Ok(if hull.is_empty() || hull.volume() <= 0.0 {
                        Geom::Empty
                    } else {
                        Geom::Solid(hull)
                    })
                })?;
                self.tag_geom(g, node.source)
            }
        })
    }

    fn minkowski(&mut self, children: Vec<Geom>, node: &Node) -> Result<Geom> {
        let mut children = self.filter_dim(children, node.source, None);
        if children.len() <= 1 {
            return Ok(children.pop().unwrap_or_default());
        }
        if children[0].dim() == Some(2) {
            let mut items = children.into_iter().filter_map(into_planar);
            let mut acc = items.next().unwrap_or_default();
            for item in items {
                self.check_cancel()?;
                acc = minkowski_2d(&acc, &item);
            }
            return Ok(planar_geom(acc));
        }
        let g = self.cached(node, |ev| ev.minkowski_3d(children))?;
        Ok(self.tag_geom(g, node.source))
    }

    fn minkowski_3d(&mut self, children: Vec<Geom>) -> Result<Geom> {
        let solids: Vec<Manifold> = children
            .into_iter()
            .filter_map(|g| self.kernel_solid(g))
            .collect();
        let mut solids = solids.into_iter();
        let Some(mut acc) = solids.next() else {
            return Ok(Geom::Empty);
        };
        for s in solids {
            self.check_cancel()?;
            let (acc_convex, s_convex) = (is_convex(&acc), is_convex(&s));
            acc = if acc_convex && s_convex {
                // Convex operands: the hull of all pairwise vertex sums.
                let (a, b) = (acc.to_mesh().vertices, s.to_mesh().vertices);
                let sums: Vec<DVec3> = a
                    .iter()
                    .flat_map(|p| b.iter().map(move |q| *p + *q))
                    .collect();
                strict_hull(&sums)
            } else if s_convex {
                self.sweep_convex(&acc, &s)?
            } else if acc_convex {
                self.sweep_convex(&s, &acc)?
            } else {
                acc.minkowski_sum(&s)
            };
        }
        Ok(solid_geom(acc))
    }

    /// Minkowski sum of any solid and a convex one: the solid, moved to a
    /// point of `convex`, united with the hull of `convex` swept over each of
    /// its triangles.
    ///
    /// `Manifold::minkowski_sum` gives the same solid, but in Manifold 4.0.0
    /// it takes 20 to 80 times longer when `convex` has flat faces of more
    /// than three corners, like OpenSCAD's spheres and cylinders.
    fn sweep_convex(&self, solid: &Manifold, convex: &Manifold) -> Result<Manifold> {
        /// Hulls united at a time: bounds the memory used, and the time
        /// before a cancellation is noticed.
        const BATCH: usize = 1000;
        let (mesh, corners) = (solid.to_mesh(), convex.to_mesh().vertices);
        let Some(&corner) = corners.first() else {
            return Ok(solid.clone());
        };
        let mut parts = vec![solid.translate(corner)];
        for triangles in mesh.triangles.chunks(BATCH) {
            self.check_cancel()?;
            let hulls: Vec<Manifold> = triangles
                .iter()
                .map(|t| {
                    let points: Vec<DVec3> = t
                        .iter()
                        .flat_map(|&i| {
                            let v = mesh.vertices[i as usize];
                            corners.iter().map(move |c| v + *c)
                        })
                        .collect();
                    Manifold::hull_of_points(&points)
                })
                .collect();
            let batch = Manifold::batch_union(&hulls);
            batch.status().ok(); // evaluates the union
            parts.push(batch);
        }
        self.check_cancel()?;
        Ok(Manifold::batch_union(&parts).as_original())
    }
}

/// `m` without its last row, which `multmatrix()` can set but which has no
/// effect on the geometry.
fn affine(m: DMat4) -> DMat4 {
    DMat4::from(DAffine3::from_mat4(m))
}

/// Scale factors that `resize()` applies to `g`.
fn resize_scale(g: &Geom, size: DVec3, auto: [bool; 3]) -> DVec3 {
    let (min, max, dims) = match g {
        Geom::Empty => return DVec3::ONE,
        Geom::Poly { ps, .. } => {
            let b = ps.triangulate().bounds();
            (b.min, b.max, 3)
        }
        Geom::Solid(m) => {
            let b = m.bounds();
            (b.min, b.max, 3)
        }
        Geom::Planar(p) => {
            let (lo, hi) = p.bounds();
            (lo.extend(0.0), hi.extend(0.0), 2)
        }
    };
    let current = max - min;
    let mut scale = DVec3::ONE;
    for i in 0..dims {
        if size[i] > 0.0 && current[i] > 0.0 {
            scale[i] = size[i] / current[i];
        }
    }
    // Auto axes take the largest of the explicit factors.
    let explicit = (0..dims)
        .filter(|&i| size[i] > 0.0 && current[i] > 0.0)
        .map(|i| scale[i])
        .fold(f64::NAN, f64::max);
    if !explicit.is_nan() {
        for i in 0..dims {
            if auto[i] && size[i] <= 0.0 {
                scale[i] = explicit;
            }
        }
    }
    scale
}

pub fn error_name(err: manifold::Error) -> &'static str {
    use manifold::Error as E;
    match err {
        E::NonFiniteVertex => "NonFiniteVertex",
        E::NotManifold => "NotManifold",
        E::VertexIndexOutOfBounds => "VertexOutOfBounds",
        E::PropertiesWrongLength => "PropertiesWrongLength",
        E::MissingPositionProperties => "MissingPositionProperties",
        E::MergeVectorsDifferentLengths => "MergeVectorsDifferentLengths",
        E::MergeIndexOutOfBounds => "MergeIndexOutOfBounds",
        E::TransformWrongLength => "TransformWrongLength",
        E::RunIndexWrongLength => "RunIndexWrongLength",
        E::FaceIdWrongLength => "FaceIDWrongLength",
        E::InvalidConstruction => "InvalidConstruction",
        E::ResultTooLarge => "ResultTooLarge",
        E::InvalidTangents => "InvalidTangents",
        E::Cancelled => "Cancelled",
        E::Unknown(_) => "Unknown",
    }
}

fn into_planar(g: Geom) -> Option<Planar> {
    match g {
        Geom::Planar(p) => Some(p),
        _ => None,
    }
}

pub fn planar_geom(p: Planar) -> Geom {
    if p.is_empty() {
        Geom::Empty
    } else {
        Geom::Planar(p)
    }
}

fn solid_geom(m: Manifold) -> Geom {
    if m.is_empty() {
        Geom::Empty
    } else {
        Geom::Solid(m)
    }
}

/// Convex hull (Andrew's monotone chain), counter-clockwise, keeping the
/// input coordinates exactly.
pub fn convex_hull_2d(points: &[DVec2]) -> Vec<DVec2> {
    let mut pts: Vec<DVec2> = points.iter().copied().filter(|p| p.is_finite()).collect();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: DVec2, a: DVec2, b: DVec2| (a - o).perp_dot(b - o);
    let mut hull: Vec<DVec2> = Vec::with_capacity(pts.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &DVec2>> = if pass == 0 {
            Box::new(pts.iter())
        } else {
            Box::new(pts.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

/// Minkowski sum of two regions: the outlines swept along each other,
/// plus each region translated by a point of the other (fills interiors).
fn minkowski_2d(a: &Planar, b: &Planar) -> Planar {
    use manifold::clipper::{self, ClipOp};
    let pa = a.to_paths();
    let pb = b.to_paths();
    let (Some(a0), Some(b0)) = (
        pa.first().and_then(|c| c.first()),
        pb.first().and_then(|c| c.first()),
    ) else {
        return Planar::default();
    };
    let mut parts: Vec<Vec<[i64; 2]>> = Vec::new();
    for ca in &pa {
        for cb in &pb {
            parts.extend(clipper::minkowski_sum(cb, ca));
        }
    }
    parts.extend(
        pa.iter()
            .map(|c| c.iter().map(|p| [p[0] + b0[0], p[1] + b0[1]]).collect()),
    );
    parts.extend(
        pb.iter()
            .map(|c| c.iter().map(|p| [p[0] + a0[0], p[1] + a0[1]]).collect()),
    );
    planar::from_paths(&planar::boolean(
        &parts,
        &[],
        ClipOp::Union,
        FillRule::NonZero,
    ))
}

/// Whether a solid equals its convex hull (to a relative 1e-9 volume).
fn is_convex(m: &Manifold) -> bool {
    let v = m.volume();
    v > 0.0 && (m.hull().volume() - v).abs() <= 1e-9 * v
}

/// Convex hull keeping only its corner points: QuickHull also keeps points
/// lying inside hull faces or on hull edges, which OpenSCAD's convex
/// minkowski drops (its `hull()` keeps them, like plain QuickHull).
fn strict_hull(points: &[DVec3]) -> Manifold {
    let hull = Manifold::hull_of_points(points);
    let mesh = hull.to_mesh();
    let mut normals: Vec<Vec<DVec3>> = vec![Vec::new(); mesh.vertices.len()];
    for (i, t) in mesh.triangles.iter().enumerate() {
        let n = mesh.face_normal(i);
        if n == DVec3::ZERO {
            continue;
        }
        for &v in t {
            let list = &mut normals[v as usize];
            if !list.iter().any(|m| m.dot(n) > 1.0 - 1e-12) {
                list.push(n);
            }
        }
    }
    let corners: Vec<DVec3> = mesh
        .vertices
        .iter()
        .zip(&normals)
        .filter(|(_, n)| n.len() >= 3)
        .map(|(p, _)| *p)
        .collect();
    if corners.len() == mesh.vertices.len() || corners.len() < 4 {
        hull
    } else {
        Manifold::hull_of_points(&corners)
    }
}
