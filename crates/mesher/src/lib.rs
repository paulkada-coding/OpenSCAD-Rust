//! Turns the evaluated CSG tree ([`geometry::csg::Node`]) into meshes using
//! the Manifold kernel: OpenSCAD-exact tessellation of primitives, then
//! transformations, booleans, extrusions and 2D operations.
//!
//! This is the contract shared by the app, the `scadr` CLI and the tests.
//!
//! How it follows OpenSCAD (observed with OpenSCAD Nightly, Manifold
//! backend):
//! - Primitives are tessellated exactly like OpenSCAD (same vertex
//!   coordinates, bit for bit) and stay plain polygon meshes until an
//!   operation needs the kernel, so a lone primitive (also transformed) is
//!   output unchanged.
//! - 2D operations run Clipper on a fixed 2^-27 grid, like OpenSCAD.
//! - Mixed 2D/3D children, invalid polyhedra and failed conversions produce
//!   OpenSCAD's warning texts.

mod cache;
mod dxf;
mod eval;
mod extrude;
mod flat;
mod fragments;
mod import;
mod planar;
mod polyset;
mod primitives;
mod svg;
mod tess;
mod text;

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use geometry::Mesh;
use geometry::csg::{Node, SourceRef};
use geometry::glam::DVec2;
use geometry::instance::{Drawing, Instance, Occurrence};

use crate::eval::{Evaluator, Geom};

pub use cache::MeshCache;
pub use fragments::fragments;

/// Result geometry of a subtree.
#[derive(Debug, Clone, Default)]
pub enum Shape {
    #[default]
    Empty,
    /// A closed 3D solid.
    Solid(Mesh),
    /// A 2D result (top-level 2D objects).
    Planar {
        /// Closed outlines: outer boundaries counter-clockwise, holes clockwise.
        outlines: Vec<Vec<DVec2>>,
        /// Triangulation of the outlines at z = 0, for display only.
        fill: Mesh,
    },
}

impl Shape {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Solid(mesh) => mesh.is_empty(),
            Self::Planar { outlines, .. } => outlines.is_empty(),
        }
    }
}

/// Severity of a [`Diagnostic`], like OpenSCAD's `WARNING:` / `ERROR:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Warning,
    Error,
}

/// A message raised while meshing, with OpenSCAD's text (no prefix) and
/// the node it is about, when known.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub level: Level,
    pub text: String,
    pub source: Option<SourceRef>,
    pub place: Place,
}

/// How a [`Diagnostic`] names its location (OpenSCAD is not uniform).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Place {
    /// ` in file f.scad, line 3`
    #[default]
    File,
    /// `, import() at line 3`
    Import,
    /// Not named.
    Hidden,
}

impl Diagnostic {
    /// Text to append to the message; `in_file` is the usual
    /// ` in file …, line …` and `line` its line number.
    pub fn location(&self, in_file: String, line: u32) -> String {
        match self.place {
            Place::File => in_file,
            Place::Import => format!(", import() at line {line}"),
            Place::Hidden => String::new(),
        }
    }
}

/// Everything produced by rendering a program's top-level nodes.
#[derive(Debug, Clone, Default)]
pub struct RenderOutput {
    /// The final geometry: what an STL export contains.
    pub shape: Shape,
    /// Subtrees marked `#`: part of `shape`, also shown highlighted.
    pub highlighted: Vec<Shape>,
    /// Subtrees marked `%`: shown transparent, excluded from `shape`.
    pub background: Vec<Shape>,
    /// For each triangle of `shape` (of `fill` for 2D results), the index into
    /// `sources` of the primitive it comes from, or `u32::MAX` when unknown.
    /// May be empty when source tracking is unavailable. In 2D the triangles
    /// do not follow the borders between united objects: each one belongs to
    /// the object that has its center.
    pub triangle_sources: Vec<u32>,
    /// Source locations referenced by `triangle_sources`. The same location
    /// can appear more than once, reached through different module calls.
    pub sources: Vec<SourceRef>,
    /// Parallel to `sources`: the chain of nested instantiations that
    /// produced each one (e.g. a module call, a `translate()` inside it,
    /// then the primitive), outermost first, ending with the source itself.
    pub source_paths: Vec<Vec<SourceRef>>,
    /// Parallel to `sources`: the RGBA of the outermost `color()` around
    /// each one, as written in the code (channels outside 0..=1, or -1 for
    /// an unparsable color, are kept), or `None` when uncolored.
    pub source_colors: Vec<Option<[f64; 4]>>,
    /// Parallel to `triangle_sources`: the index into `instances` of the
    /// object each triangle belongs to, or `u32::MAX` when unknown.
    pub triangle_instances: Vec<u32>,
    /// Every object evaluated, one per copy: `sources` tells the code,
    /// this also tells which iteration of a loop, where it is and what shape
    /// it has. Includes objects without triangles of their own in `shape`
    /// (covered by others, consumed by `hull()`, marked `%`). The 2D objects
    /// inside an extrusion are not listed: the extrusion is.
    pub instances: Vec<Instance>,
    /// Every 2D shape with numbers of its own, also inside extrusions.
    pub drawings: Vec<Drawing>,
    /// Every statement evaluated, once per evaluation: tells how many times
    /// some code was run, and where each copy is. Instances refer to it.
    pub occurrences: Vec<Occurrence>,
    /// OpenSCAD-style warnings raised while meshing (without the
    /// `WARNING:` prefix).
    pub warnings: Vec<String>,
    /// Parallel to `warnings`: the node that triggered each warning (the
    /// location OpenSCAD appends as ` in file …, line N`), when known.
    pub warning_sources: Vec<Option<SourceRef>>,
    /// All messages (warnings and OpenSCAD `ERROR:`s that do not stop the
    /// render), in order, with their source nodes.
    pub diagnostics: Vec<Diagnostic>,
    /// Files read (or looked for) by `import()` and `surface()`: the result
    /// changes when they do. May contain repetitions.
    pub imported_files: Vec<PathBuf>,
}

impl RenderOutput {
    /// For each triangle of `shape`, the color of the
    /// outermost `color()` around the code that made it (see
    /// [`RenderOutput::source_colors`]); empty when no triangle is colored.
    /// Faces cut by an uncolored operand of `difference()` stay uncolored
    /// (OpenSCAD gives them its green "cut face" color).
    pub fn triangle_colors(&self) -> Vec<Option<[f64; 4]>> {
        let colors: Vec<Option<[f64; 4]>> = self
            .triangle_sources
            .iter()
            .map(|&s| self.source_colors.get(s as usize).copied().flatten())
            .collect();
        if colors.iter().all(Option::is_none) {
            Vec::new()
        } else {
            colors
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderOptions {
    /// Checked between operations; when set, rendering stops with
    /// [`RenderError::Cancelled`].
    pub cancel: Option<Arc<AtomicBool>>,
    /// Slow results kept from earlier renders; pass the same one to every
    /// render. Without it, they are reused only within this render.
    pub cache: Option<MeshCache>,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("evaluation cancelled")]
    Cancelled,
    #[error("geometry kernel error: {0}")]
    Kernel(String),
}

/// Renders the top-level nodes returned by the evaluator (their implicit
/// union), honoring the `!`, `#`, `%` modifiers like OpenSCAD.
pub fn render(nodes: &[Node], options: &RenderOptions) -> Result<RenderOutput, RenderError> {
    render_with_files(nodes, options, &[])
}

/// Like [`render`], with the paths of the source files indexed by
/// [`SourceRef::file`] (as listed by the evaluator): `import()` and
/// `surface()` then resolve relative paths against the directory of the
/// file containing the call, like OpenSCAD. Without an entry they resolve
/// against the current directory.
pub fn render_with_files(
    nodes: &[Node],
    options: &RenderOptions,
    files: &[PathBuf],
) -> Result<RenderOutput, RenderError> {
    // The kernel reports C++ exceptions (e.g. out of memory) as panics.
    match std::panic::catch_unwind(AssertUnwindSafe(|| render_inner(nodes, options, files))) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
                .unwrap_or_else(|| "internal error".into());
            Err(RenderError::Kernel(message))
        }
    }
}

/// First subtree marked `!` (depth first), like OpenSCAD.
fn find_root(nodes: &[Node]) -> Option<&Node> {
    nodes.iter().find_map(|node| {
        if node.modifiers.root {
            Some(node)
        } else {
            find_root(&node.children)
        }
    })
}

fn render_inner(
    nodes: &[Node],
    options: &RenderOptions,
    files: &[PathBuf],
) -> Result<RenderOutput, RenderError> {
    let mut ev = Evaluator::new(options, files);
    let geom = match find_root(nodes) {
        Some(root) => ev.eval(root)?,
        None => ev.eval_top(nodes)?,
    };
    let mut out = RenderOutput::default();
    let (shape, triangle_instances) = to_shape(&mut ev, geom, true)?;
    out.shape = shape;
    out.triangle_instances = triangle_instances;
    out.triangle_sources = out
        .triangle_instances
        .iter()
        .map(|&i| ev.instances.get(i as usize).map_or(u32::MAX, |x| x.source))
        .collect();
    out.highlighted = std::mem::take(&mut ev.highlighted)
        .into_iter()
        .map(|g| to_shape(&mut ev, g, false).map(|(s, _)| s))
        .collect::<Result<_, _>>()?;
    for (node, world) in std::mem::take(&mut ev.background) {
        let g = ev.eval_background(&node, world)?;
        let (shape, _) = to_shape(&mut ev, g, false)?;
        if !shape.is_empty() {
            out.background.push(shape);
        }
    }
    out.instances = std::mem::take(&mut ev.instances);
    out.drawings = std::mem::take(&mut ev.drawings);
    out.occurrences = std::mem::take(&mut ev.occurrences);
    out.sources = std::mem::take(&mut ev.sources);
    out.source_paths = std::mem::take(&mut ev.source_paths);
    out.source_colors = std::mem::take(&mut ev.source_colors);
    (out.warnings, out.warning_sources) = ev
        .diagnostics
        .iter()
        .filter(|d| d.level == Level::Warning)
        .map(|d| (d.text.clone(), d.source))
        .unzip();
    out.diagnostics = std::mem::take(&mut ev.diagnostics);
    out.imported_files = std::mem::take(&mut ev.imported_files);
    Ok(out)
}

/// Final mesh of a geometry, with per-triangle instance indices when
/// `track` is set.
fn to_shape(ev: &mut Evaluator, g: Geom, track: bool) -> Result<(Shape, Vec<u32>), RenderError> {
    Ok(match g {
        Geom::Empty => (Shape::Empty, Vec::new()),
        Geom::Poly { ps, instance } => {
            let mesh = ps.triangulate();
            let instances = if track {
                vec![instance.unwrap_or(u32::MAX); mesh.triangles.len()]
            } else {
                Vec::new()
            };
            (Shape::Solid(mesh), instances)
        }
        Geom::Solid(m) => {
            if let Err(err) = m.status() {
                ev.error(
                    format!("[manifold] operation failed: {}", eval::error_name(err)),
                    None,
                );
                return Ok((Shape::Empty, Vec::new()));
            }
            let (mesh, runs) = m.to_mesh_with_runs();
            let mut instances = Vec::new();
            if track {
                instances = vec![u32::MAX; mesh.triangles.len()];
                for run in runs {
                    if let Some(&id) = ev.original_instances.get(&run.original_id) {
                        instances[run.triangles].fill(id);
                    }
                }
            }
            if mesh.is_empty() {
                (Shape::Empty, Vec::new())
            } else {
                (Shape::Solid(mesh), instances)
            }
        }
        Geom::Planar(p) => {
            let fill = p.fill_mesh();
            let instances = if track {
                flat::owners(&fill, &ev.pieces, &ev.instances)
            } else {
                Vec::new()
            };
            (
                Shape::Planar {
                    outlines: p.contours,
                    fill,
                },
                instances,
            )
        }
    })
}
