//! Selection of faces and edges in the 3D view, with their measures: the
//! "Face" and "Edge" modes of the viewport. The "Code" mode (click on the
//! model → code) is in [`crate::selection`].
//!
//! Faces and edges are recovered from the mesh by `geometry::topology` in a
//! background thread, the first time they are needed for a model: nothing is
//! computed in the Code mode.

use std::sync::mpsc::Receiver;

use eframe::egui::{self, Key};
use geometry::Mesh;
use geometry::glam::{DMat4, DVec3};
use geometry::pick::{EdgeIndex, MeshIndex, PickRay};
use geometry::topology::{EdgeKind, FaceKind, Topology};
use render::wgpu;
use viewer::Viewport;

use crate::app::info_row;
use crate::icons::Icon;
use crate::look;
use crate::selection::Selection;

/// How near an edge the pointer must be, in screen points.
const EDGE_REACH: f64 = 6.0;
/// Directions closer than this are parallel (degrees).
const PARALLEL_DEG: f64 = 0.05;

/// What a click on the model selects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PickMode {
    #[default]
    Code,
    Face,
    Edge,
}

impl PickMode {
    const ALL: [Self; 3] = [Self::Code, Self::Face, Self::Edge];

    fn icon(self) -> Icon {
        match self {
            Self::Code => Icon::SelectObject,
            Self::Face => Icon::SelectFace,
            Self::Edge => Icon::SelectEdge,
        }
    }

    fn key(self) -> Key {
        match self {
            Self::Code => Key::Num1,
            Self::Face => Key::Num2,
            Self::Edge => Key::Num3,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Code => "Select objects, and the code that made them (1)",
            Self::Face => "Select faces and measure them (2)",
            Self::Edge => "Select edges and measure them (3)",
        }
    }
}

/// The displayed model, ready for picking its faces and edges.
struct Shape {
    mesh: Mesh,
    /// The object each triangle belongs to, when known.
    labels: Option<Vec<u32>>,
    topology: Topology,
    triangles: MeshIndex,
    edges: EdgeIndex,
}

impl Shape {
    fn new(mesh: Mesh, labels: Option<Vec<u32>>) -> Self {
        let topology = Topology::new(&mesh, labels.as_deref());
        Self {
            triangles: MeshIndex::new(&mesh),
            edges: EdgeIndex::new(&mesh, &topology),
            topology,
            mesh,
            labels,
        }
    }

    /// The object a face belongs to: faces never span two of them.
    fn object_of_face(&self, face: usize) -> Option<u32> {
        let triangle = *self.topology.faces()[face].triangles.first()?;
        self.labels.as_ref()?.get(triangle as usize).copied()
    }

    fn objects_of_edge(&self, edge: usize) -> impl Iterator<Item = u32> + '_ {
        let faces = self.topology.edges()[edge].faces;
        faces
            .into_iter()
            .flatten()
            .filter_map(|face| self.object_of_face(face as usize))
    }

    /// What is needed to find a face or an edge again in another mesh.
    fn trace(&self, mode: PickMode, element: usize) -> Option<Trace> {
        let average = |points: &mut dyn Iterator<Item = DVec3>| {
            let (sum, count) = points.fold((DVec3::ZERO, 0.0), |(s, n), p| (s + p, n + 1.0));
            sum / f64::max(count, 1.0)
        };
        match mode {
            PickMode::Code => None,
            PickMode::Face => {
                let face = &self.topology.faces()[element];
                let (kind, point, direction) = match face.kind {
                    FaceKind::Plane { origin, normal } => (TraceKind::Plane, origin, normal),
                    FaceKind::Cylinder { origin, axis, .. } => (TraceKind::Cylinder, origin, axis),
                    FaceKind::Other => {
                        let mesh = &self.mesh;
                        let mut corners = face
                            .triangles
                            .iter()
                            .flat_map(|&t| mesh.triangle(t as usize));
                        (TraceKind::Surface, average(&mut corners), DVec3::ZERO)
                    }
                };
                Some(Trace {
                    object: self.object_of_face(element)?,
                    kind,
                    point,
                    direction,
                })
            }
            PickMode::Edge => {
                let edge = &self.topology.edges()[element];
                let middle = average(&mut edge.points.iter().copied());
                let (kind, point, direction) = match edge.kind {
                    EdgeKind::Line => {
                        let ends = edge.points.first().zip(edge.points.last());
                        let along = ends.map_or(DVec3::ZERO, |(a, b)| *b - *a);
                        (TraceKind::Line, middle, along.normalize_or_zero())
                    }
                    EdgeKind::Circle { center, axis, .. } => (TraceKind::Circle, center, axis),
                    EdgeKind::Other => (TraceKind::Curve, middle, DVec3::ZERO),
                };
                Some(Trace {
                    object: self.objects_of_edge(element).next()?,
                    kind,
                    point,
                    direction,
                })
            }
        }
    }

    /// The face or edge of the same object that is most like a traced one.
    fn find(&self, mode: PickMode, wanted: &Trace) -> Option<usize> {
        let count = match mode {
            PickMode::Code => 0,
            PickMode::Face => self.topology.faces().len(),
            PickMode::Edge => self.topology.edges().len(),
        };
        let of_object = |element: usize| match mode {
            PickMode::Code => false,
            PickMode::Face => self.object_of_face(element) == Some(wanted.object),
            PickMode::Edge => self.objects_of_edge(element).any(|o| o == wanted.object),
        };
        (0..count)
            .filter(|&element| of_object(element))
            .filter_map(|element| Some((element, self.trace(mode, element)?)))
            .filter(|(_, found)| found.kind == wanted.kind && found.points_like(wanted))
            .map(|(element, found)| (element, found.point.distance_squared(wanted.point)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(element, _)| element)
    }

    /// The face or edge under a ray, with a triangle it belongs to.
    fn pick(&self, mode: PickMode, ray: &PickRay) -> Option<(usize, usize)> {
        let triangle = self
            .triangles
            .raycast(&self.mesh, ray.origin, ray.direction)
            .map(|hit| hit.triangle);
        match mode {
            PickMode::Code => None,
            PickMode::Face => {
                let triangle = triangle?;
                Some((self.topology.face_of(triangle)?, triangle))
            }
            PickMode::Edge => {
                let hit = self
                    .edges
                    .pick(&self.mesh, &self.triangles, ray, EDGE_REACH)?;
                let faces = self.topology.edges()[hit.edge].faces;
                // The code of the side the pointer is on, if it is on one.
                let beside = triangle.filter(|&t| {
                    let face = self.topology.face_of(t).map(|f| f as u32);
                    face.is_some() && faces.contains(&face)
                });
                let first = || {
                    let face = faces.iter().flatten().next()?;
                    let triangles = &self.topology.faces()[*face as usize].triangles;
                    triangles.first().map(|&t| t as usize)
                };
                Some((hit.edge, beside.or_else(first)?))
            }
        }
    }

    /// Geometry to highlight for some faces or edges.
    fn highlight(&self, mode: PickMode, elements: &[usize]) -> (Option<Mesh>, Vec<[DVec3; 2]>) {
        match mode {
            PickMode::Code => (None, Vec::new()),
            PickMode::Face => {
                let mut all = Mesh::new();
                for &face in elements {
                    let part = self.topology.face_mesh(&self.mesh, face);
                    let first = all.vertices.len() as u32;
                    all.vertices.extend(part.vertices);
                    all.triangles
                        .extend(part.triangles.iter().map(|t| t.map(|v| v + first)));
                }
                (Some(all), Vec::new())
            }
            PickMode::Edge => {
                let edges = self.topology.edges();
                let segments = elements.iter().flat_map(|&e| edges[e].segments());
                (None, segments.collect())
            }
        }
    }

    fn measure(&self, mode: PickMode, element: usize) -> Measures {
        match mode {
            PickMode::Code => Measures::default(),
            PickMode::Face => self.measure_face(element),
            PickMode::Edge => self.measure_edge(element),
        }
    }

    fn measure_face(&self, index: usize) -> Measures {
        let face = &self.topology.faces()[index];
        let size = self.topology.face_size(&self.mesh, index);
        let mut rows = Vec::new();
        let (title, datum) = match face.kind {
            FaceKind::Plane { origin, normal } => {
                if let Some([along, across]) = size {
                    rows.push(("Size", format!("{} × {} mm", number(along), number(across))));
                }
                rows.push(("Normal", vector(normal)));
                ("Flat face", Datum::Plane { origin, normal })
            }
            FaceKind::Cylinder {
                origin,
                axis,
                radius,
            } => {
                rows.push(("Radius", mm(radius)));
                rows.push(("Diameter", mm(2.0 * radius)));
                if let Some([length, _]) = size {
                    rows.push(("Length", mm(length)));
                }
                rows.push(("Axis", vector(axis)));
                ("Cylindrical face", Datum::Axis { origin, axis })
            }
            FaceKind::Other => ("Curved face", Datum::Freeform),
        };
        rows.push(("Area", format!("{} mm²", number(face.area))));
        Measures { title, rows, datum }
    }

    fn measure_edge(&self, index: usize) -> Measures {
        let edge = &self.topology.edges()[index];
        let length = ("Length", mm(edge.length()));
        match edge.kind {
            EdgeKind::Line => {
                let (start, end) = match edge.points.as_slice() {
                    [start, .., end] => (*start, *end),
                    _ => (DVec3::ZERO, DVec3::ZERO),
                };
                Measures {
                    title: "Straight edge",
                    rows: vec![
                        length,
                        ("Direction", vector((end - start).normalize_or_zero())),
                    ],
                    datum: Datum::Line { start, end },
                }
            }
            EdgeKind::Circle {
                center,
                axis,
                radius,
            } => Measures {
                title: if edge.closed { "Circle" } else { "Arc" },
                rows: vec![
                    ("Radius", mm(radius)),
                    ("Diameter", mm(2.0 * radius)),
                    length,
                    ("Center", vector(center)),
                ],
                datum: Datum::Center { center, axis },
            },
            EdgeKind::Other => Measures {
                title: "Curved edge",
                rows: vec![length],
                datum: Datum::Freeform,
            },
        }
    }
}

/// Cosine of the largest angle between a face or an edge and the same one
/// after a change.
const SAME_DIRECTION: f64 = 0.99;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraceKind {
    Plane,
    Cylinder,
    Surface,
    Line,
    Circle,
    Curve,
}

/// A face or an edge, described so that it can be found again after the model
/// has changed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Trace {
    /// The object it is on, as given by the labels of the triangles.
    object: u32,
    kind: TraceKind,
    point: DVec3,
    /// Normal or axis, zero when it has none.
    direction: DVec3,
}

impl Trace {
    fn points_like(&self, other: &Self) -> bool {
        let cosine = self.direction.dot(other.direction);
        match self.kind {
            // The normal of a flat face points out of the object.
            TraceKind::Plane => cosine > SAME_DIRECTION,
            TraceKind::Cylinder | TraceKind::Line | TraceKind::Circle => {
                cosine.abs() > SAME_DIRECTION
            }
            TraceKind::Surface | TraceKind::Curve => true,
        }
    }

    /// The same element on the object that took the place of its own.
    fn moved(&self, object: u32, motion: &DMat4) -> Self {
        let direction = match self.kind {
            // Normals follow the inverse transposed.
            TraceKind::Plane => {
                (motion.inverse().transpose() * self.direction.extend(0.0)).truncate()
            }
            _ => motion.transform_vector3(self.direction),
        };
        Self {
            object,
            kind: self.kind,
            point: motion.transform_point3(self.point),
            direction: direction.normalize_or_zero(),
        }
    }
}

/// The ideal shape of an element, for distances and angles.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Datum {
    Plane {
        origin: DVec3,
        normal: DVec3,
    },
    Axis {
        origin: DVec3,
        axis: DVec3,
    },
    Line {
        start: DVec3,
        end: DVec3,
    },
    Center {
        center: DVec3,
        axis: DVec3,
    },
    #[default]
    Freeform,
}

/// What the panel says about an element.
#[derive(Debug, Clone, Default, PartialEq)]
struct Measures {
    title: &'static str,
    rows: Vec<(&'static str, String)>,
    datum: Datum,
}

/// Distance and angle between two elements, as rows for the panel.
fn between(a: Datum, b: Datum) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    match (a, b) {
        (
            Datum::Plane { origin, normal },
            Datum::Plane {
                origin: other,
                normal: other_normal,
            },
        ) => {
            let angle = acute_angle(normal, other_normal);
            if angle < PARALLEL_DEG {
                rows.push(("Distance", mm((other - origin).dot(normal).abs())));
            }
            rows.push(("Angle", degrees(angle)));
        }
        (Datum::Plane { origin, normal }, Datum::Axis { origin: on, axis })
        | (Datum::Axis { origin: on, axis }, Datum::Plane { origin, normal }) => {
            let angle = 90.0 - acute_angle(normal, axis);
            if angle < PARALLEL_DEG {
                rows.push(("Distance to the axis", mm((on - origin).dot(normal).abs())));
            }
            rows.push(("Angle with the axis", degrees(angle)));
        }
        (
            Datum::Axis { origin, axis },
            Datum::Axis {
                origin: other,
                axis: other_axis,
            },
        ) => {
            let angle = acute_angle(axis, other_axis);
            let offset = other - origin;
            let across = axis.cross(other_axis);
            let distance = if angle < PARALLEL_DEG {
                offset.cross(axis).length()
            } else {
                offset.dot(across.normalize_or_zero()).abs()
            };
            rows.push(("Distance between axes", mm(distance)));
            rows.push(("Angle", degrees(angle)));
        }
        (
            Datum::Line { start, end },
            Datum::Line {
                start: other_start,
                end: other_end,
            },
        ) => {
            let direction = (end - start).normalize_or_zero();
            let other = (other_end - other_start).normalize_or_zero();
            let angle = acute_angle(direction, other);
            if angle < PARALLEL_DEG {
                let distance = (other_start - start).cross(direction).length();
                rows.push(("Distance", mm(distance)));
            } else {
                let distance = segment_distance([start, end], [other_start, other_end]);
                rows.push(("Shortest distance", mm(distance)));
            }
            rows.push(("Angle", degrees(angle)));
        }
        (
            Datum::Center { center, axis },
            Datum::Center {
                center: other,
                axis: other_axis,
            },
        ) => {
            rows.push(("Distance between centers", mm(center.distance(other))));
            rows.push(("Angle", degrees(acute_angle(axis, other_axis))));
        }
        (Datum::Line { start, end }, Datum::Center { center, .. })
        | (Datum::Center { center, .. }, Datum::Line { start, end }) => {
            let direction = (end - start).normalize_or_zero();
            let distance = (center - start).cross(direction).length();
            rows.push(("Distance from line to center", mm(distance)));
        }
        // Faces and edges are never selected together.
        _ => rows.push(("Distance", "not available for curved shapes".into())),
    }
    rows
}

/// Angle between two directions regardless of which way they point, 0 to 90.
fn acute_angle(a: DVec3, b: DVec3) -> f64 {
    a.cross(b).length().atan2(a.dot(b).abs()).to_degrees()
}

/// Shortest distance between two segments of non-zero length that are not
/// parallel.
fn segment_distance([a, b]: [DVec3; 2], [c, d]: [DVec3; 2]) -> f64 {
    let (u, v, w) = (b - a, d - c, a - c);
    let (uu, uv, vv) = (u.dot(u), u.dot(v), v.dot(v));
    let (uw, vw) = (u.dot(w), v.dot(w));
    let determinant = uu * vv - uv * uv;
    // The nearest points of the two lines, moved back into the segments.
    let s = ((uv * vw - vv * uw) / determinant).clamp(0.0, 1.0);
    let t = (uv * s + vw) / vv;
    let (s, t) = if t < 0.0 {
        ((-uw / uu).clamp(0.0, 1.0), 0.0)
    } else if t > 1.0 {
        (((uv - uw) / uu).clamp(0.0, 1.0), 1.0)
    } else {
        (s, t)
    };
    (w + u * s - v * t).length()
}

/// At most three decimals, without useless zeros.
fn number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let text = if text == "-0" { "0" } else { text };
    text.to_string()
}

fn mm(value: f64) -> String {
    format!("{} mm", number(value))
}

fn degrees(value: f64) -> String {
    format!("{}°", number(value))
}

fn vector(v: DVec3) -> String {
    format!("{}, {}, {}", number(v.x), number(v.y), number(v.z))
}

/// The selected faces or edges, as the tools see them.
#[derive(Clone, Copy)]
pub struct Picked<'a> {
    /// Faces or edges.
    pub mode: PickMode,
    /// The model they are on.
    pub mesh: &'a Mesh,
    /// The object (`mesher::RenderOutput::instances`) each triangle belongs to.
    pub objects: Option<&'a [u32]>,
    pub topology: &'a Topology,
    /// Indices in `Topology::faces` or `edges`, never empty, in the order of
    /// the clicks.
    pub selected: &'a [usize],
    /// Changes when other elements are selected.
    pub revision: u64,
}

/// Outcome of a click on the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// The faces and edges are not known yet.
    NotReady,
    /// The selection is as it was.
    Unchanged,
    Cleared,
    /// Something was selected; the triangle tells which code made it.
    Selected {
        triangle: usize,
    },
}

/// Face and edge selection of the viewport.
#[derive(Default)]
pub struct Elements {
    mode: PickMode,
    /// Changes when other elements are selected.
    revision: u64,
    /// The displayed model, once analyzed.
    shape: Option<Shape>,
    analysis: Option<Receiver<Shape>>,
    /// Faces or edges, depending on the mode, in the order of the clicks.
    selected: Vec<usize>,
    /// Elements selected before the model changed, to be found again in the new
    /// one once it has been analyzed.
    lost: Vec<Trace>,
    hovered: Option<usize>,
    /// The ray `hovered` was computed for.
    last_ray: Option<PickRay>,
    /// Measures of the selected elements.
    measures: Vec<Measures>,
    selection_changed: bool,
    hover_changed: bool,
}

impl Elements {
    pub fn mode(&self) -> PickMode {
        self.mode
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    /// The selected faces or edges, for the tools.
    pub fn picked(&self) -> Option<Picked<'_>> {
        let shape = self.shape.as_ref().filter(|_| self.has_selection())?;
        Some(Picked {
            mode: self.mode,
            mesh: &shape.mesh,
            objects: shape.labels.as_deref(),
            topology: &shape.topology,
            selected: &self.selected,
            revision: self.revision,
        })
    }

    /// Whether the faces or edges that were selected are still being looked for
    /// in the new model.
    pub fn is_recovering(&self) -> bool {
        !self.lost.is_empty()
    }

    /// The highlight of the viewport was replaced by something else: puts it
    /// back.
    pub fn restore_highlight(&mut self) {
        self.selection_changed = true;
    }

    /// Switches what a click selects, forgetting the selection.
    pub fn set_mode(&mut self, mode: PickMode, viewport: &mut Viewport, device: &wgpu::Device) {
        self.mode = mode;
        self.forget_elements();
        viewport.set_selection(device, None);
        viewport.set_selection_lines(device, &[]);
        viewport.set_hover(device, None, &[]);
    }

    /// To be called when the displayed geometry was replaced, which also
    /// removed the highlights from the viewport.
    pub fn model_changed(&mut self) {
        self.shape = None;
        self.analysis = None;
        self.forget_elements();
    }

    /// Like [`Self::model_changed`], for a new version of the same model: the
    /// selection is kept. `continuation` gives the object that took the place
    /// of an old one, and how it moved.
    pub fn model_updated(&mut self, continuation: impl Fn(u32) -> Option<(u32, DMat4)>) {
        let traces = match &self.shape {
            Some(shape) => self
                .selected
                .iter()
                .filter_map(|&element| shape.trace(self.mode, element))
                .collect(),
            // The previous version was not analyzed in time.
            None => std::mem::take(&mut self.lost),
        };
        self.model_changed();
        self.lost = traces
            .iter()
            .filter_map(|trace| {
                let (object, motion) = continuation(trace.object)?;
                Some(trace.moved(object, &motion))
            })
            .collect();
    }

    /// Finds the elements selected before the model changed. Returns whether
    /// there were some and none is left.
    fn recover(&mut self) -> bool {
        let lost = std::mem::take(&mut self.lost);
        let Some(shape) = self.shape.as_ref().filter(|_| !lost.is_empty()) else {
            return false;
        };
        self.selected = lost
            .iter()
            .filter_map(|trace| shape.find(self.mode, trace))
            .collect();
        self.selected.dedup();
        self.measures = self
            .selected
            .iter()
            .map(|&e| shape.measure(self.mode, e))
            .collect();
        self.selection_changed = true;
        self.revision += 1;
        self.selected.is_empty()
    }

    fn forget_elements(&mut self) {
        self.selected.clear();
        self.lost.clear();
        self.measures.clear();
        self.hovered = None;
        self.last_ray = None;
        self.revision += 1;
        self.selection_changed = false;
        self.hover_changed = false;
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.lost.clear();
        self.measures.clear();
        self.revision += 1;
        self.selection_changed = true;
    }

    /// Starts analyzing the displayed solid if its faces and edges are needed
    /// and not known, and receives the result. `labels` is a number per
    /// triangle that tells apart the objects of the model. Returns whether the
    /// elements selected before a change of the model no longer exist.
    pub fn prepare(
        &mut self,
        solid: Option<&Mesh>,
        labels: Option<&[u32]>,
        ctx: &egui::Context,
    ) -> bool {
        if self.mode == PickMode::Code || self.shape.is_some() {
            return false;
        }
        if let Some(analysis) = &self.analysis {
            // Should the analysis fail, keeping the receiver avoids trying again
            // on every frame.
            if let Ok(shape) = analysis.try_recv() {
                self.shape = Some(shape);
                self.analysis = None;
                return self.recover();
            }
            return false;
        }
        let Some(solid) = solid else {
            return false;
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let (mesh, labels) = (solid.clone(), labels.map(<[u32]>::to_vec));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Shape::new(mesh, labels));
            ctx.request_repaint();
        });
        self.analysis = Some(receiver);
        false
    }

    /// Updates what is under the mouse.
    pub fn hover(&mut self, ray: Option<PickRay>) {
        let Some(shape) = &self.shape else {
            return;
        };
        if self.mode == PickMode::Code || self.last_ray == ray {
            return;
        }
        self.last_ray = ray;
        let hovered = ray
            .and_then(|ray| shape.pick(self.mode, &ray))
            .map(|(element, _)| element);
        if hovered != self.hovered {
            self.hovered = hovered;
            self.hover_changed = true;
        }
    }

    /// Selects what is under the ray; with `extend` (Shift), next to what is
    /// selected already, up to `most` elements: the last one is replaced.
    pub fn click(&mut self, ray: &PickRay, extend: bool, most: usize) -> Click {
        let Some(shape) = &self.shape else {
            return Click::NotReady;
        };
        let Some((element, triangle)) = shape.pick(self.mode, ray) else {
            if extend || self.selected.is_empty() {
                return Click::Unchanged;
            }
            self.clear_selection();
            return Click::Cleared;
        };
        if !extend {
            self.selected.clear();
        } else if self.selected.contains(&element) {
            return Click::Unchanged;
        }
        self.selected.truncate(most.max(1) - 1);
        self.selected.push(element);
        self.revision += 1;
        self.measures = self
            .selected
            .iter()
            .map(|&e| shape.measure(self.mode, e))
            .collect();
        self.selection_changed = true;
        Click::Selected { triangle }
    }

    /// Sends the highlights that changed to the viewport. Returns whether it
    /// must be drawn again.
    pub fn show_highlights(&mut self, viewport: &mut Viewport, device: &wgpu::Device) -> bool {
        let changed = self.selection_changed || self.hover_changed;
        let Some(shape) = self.shape.as_ref().filter(|_| changed) else {
            return false;
        };
        if self.selection_changed {
            let (mesh, lines) = shape.highlight(self.mode, &self.selected);
            viewport.set_selection(device, mesh.as_ref());
            viewport.set_selection_lines(device, &lines);
        }
        if self.hover_changed {
            let (mesh, lines) = shape.highlight(self.mode, self.hovered.as_slice());
            viewport.set_hover(device, mesh.as_ref(), &lines);
        }
        self.selection_changed = false;
        self.hover_changed = false;
        true
    }

    /// The buttons that choose what clicks select; returns the newly chosen
    /// mode.
    pub fn mode_ui(&self, ui: &mut egui::Ui) -> Option<PickMode> {
        let mut chosen = None;
        for mode in PickMode::ALL {
            let selected = mode == self.mode;
            if look::icon_button(ui, mode.icon(), selected, mode.hint()).clicked() && !selected {
                chosen = Some(mode);
            }
        }
        chosen
    }

    /// The mode chosen with the keys 1, 2, 3, to be called when no text field
    /// has the focus.
    pub fn take_mode_key(&self, ctx: &egui::Context) -> Option<PickMode> {
        ctx.input_mut(|input| {
            PickMode::ALL
                .into_iter()
                .find(|mode| input.consume_key(egui::Modifiers::NONE, mode.key()))
        })
        .filter(|&mode| mode != self.mode)
    }

    /// The "Selection" section of the model panel in the Face and Edge modes;
    /// `code` is the code that made the last selected element, `most` how many
    /// can be selected. Returns whether the selection must be cleared.
    pub fn panel_ui(&self, ui: &mut egui::Ui, code: Option<&Selection>, most: usize) -> bool {
        let mut clear = false;
        ui.horizontal(|ui| {
            crate::look::title(ui, crate::icons::Icon::SelectObject, "Selection");
            if self.has_selection() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clear = ui
                        .small_button("Clear")
                        .on_hover_text("Clear the selection (Esc)")
                        .clicked();
                });
            }
        });
        if self.shape.is_none() {
            ui.weak("Finding the faces and edges of the model…");
            return clear;
        }
        if self.measures.is_empty() {
            ui.weak(match self.mode {
                PickMode::Edge => "Click an edge to measure it.",
                _ => "Click a face to measure it.",
            });
            return clear;
        }

        let grid = |ui: &mut egui::Ui, id: usize, rows: &[(&'static str, String)]| {
            egui::Grid::new(("element_measures", id))
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    for (name, value) in rows {
                        info_row(ui, name, value);
                    }
                });
        };
        // A long list would push the rest of the panel away.
        let listed = if self.measures.len() > 2 {
            ui.label(format!("{} selected", self.measures.len()));
            &[]
        } else {
            self.measures.as_slice()
        };
        for (i, measures) in listed.iter().enumerate() {
            ui.add_space(4.0);
            ui.label(if self.measures.len() > 1 {
                format!("{}. {}", i + 1, measures.title)
            } else {
                measures.title.to_string()
            });
            grid(ui, i, &measures.rows);
        }
        if let [first, second] = self.measures.as_slice() {
            ui.add_space(6.0);
            ui.strong("Between them");
            grid(ui, 2, &between(first.datum, second.datum));
        } else if self.measures.len() == 1 && most > 1 {
            ui.weak("Shift+click a second one to measure between them.");
        }

        if let Some(code) = code {
            let location = &code.current().location;
            ui.add_space(8.0);
            ui.label(location.describe());
            ui.add(
                egui::Label::new(egui::RichText::new(location.summary()).monospace()).truncate(),
            )
            .on_hover_text(&location.snippet);
        }
        clear
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use mesher::{RenderOptions, RenderOutput};
    use scad_eval::{EvalOptions, Evaluator};

    fn render(path: &Path, code: &str) -> (Mesh, Vec<u32>) {
        let mut evaluator = Evaluator::new(EvalOptions::default());
        let (nodes, error) = evaluator.run(path, code);
        assert!(error.is_none());
        let output: RenderOutput =
            mesher::render(&nodes, &RenderOptions::default()).expect("render");
        match output.shape {
            mesher::Shape::Solid(mesh) => (mesh, output.triangle_instances),
            other => panic!("not a solid: {other:?}"),
        }
    }

    fn shape(code: &str) -> Shape {
        let (mesh, labels) = render(Path::new("model.scad"), code);
        assert_eq!(labels.len(), mesh.triangle_count());
        Shape::new(mesh, Some(labels))
    }

    /// Numbers of planes, cylinders and other faces.
    fn faces(shape: &Shape) -> [usize; 3] {
        let count = |wanted: fn(&FaceKind) -> bool| {
            let faces = shape.topology.faces().iter();
            faces.filter(|f| wanted(&f.kind)).count()
        };
        [
            count(|k| matches!(k, FaceKind::Plane { .. })),
            count(|k| matches!(k, FaceKind::Cylinder { .. })),
            count(|k| matches!(k, FaceKind::Other)),
        ]
    }

    /// Numbers of lines, circles and other edges.
    fn edges(shape: &Shape) -> [usize; 3] {
        let count = |wanted: fn(&EdgeKind) -> bool| {
            let edges = shape.topology.edges().iter();
            edges.filter(|e| wanted(&e.kind)).count()
        };
        [
            count(|k| matches!(k, EdgeKind::Line)),
            count(|k| matches!(k, EdgeKind::Circle { .. })),
            count(|k| matches!(k, EdgeKind::Other)),
        ]
    }

    fn radii(shape: &Shape) -> Vec<f64> {
        shape
            .topology
            .faces()
            .iter()
            .filter_map(|f| match f.kind {
                FaceKind::Cylinder { radius, .. } => Some(radius),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn simple_solids() {
        let cube = shape("cube([20, 10, 5]);");
        assert_eq!((faces(&cube), edges(&cube)), ([6, 0, 0], [12, 0, 0]));
        let prism = shape("cylinder(r = 5, h = 10, $fn = 8);");
        assert_eq!((faces(&prism), edges(&prism)), ([10, 0, 0], [24, 0, 0]));
        for sides in [32, 100] {
            let cylinder = shape(&format!("cylinder(r = 5, h = 10, $fn = {sides});"));
            assert_eq!(
                (faces(&cylinder), edges(&cylinder)),
                ([2, 1, 0], [0, 2, 0]),
                "{sides}"
            );
            assert!((radii(&cylinder)[0] - 5.0).abs() < 1e-6);
        }
        let sphere = shape("sphere(10, $fn = 32);");
        assert_eq!((faces(&sphere), edges(&sphere)), ([0, 0, 1], [0, 0, 0]));
        let torus = shape("rotate_extrude($fn = 64) translate([20, 0]) circle(3, $fn = 32);");
        assert_eq!((faces(&torus), edges(&torus)), ([0, 0, 1], [0, 0, 0]));
    }

    #[test]
    fn drilled_cube() {
        let drilled = shape(
            "difference() {\n  cube([20, 20, 10]);\n  \
             translate([10, 10, -1]) cylinder(d = 6, h = 12, $fn = 48);\n}",
        );
        assert_eq!(faces(&drilled), [6, 1, 0]);
        assert_eq!(edges(&drilled), [12, 2, 0]);
        assert!((radii(&drilled)[0] - 3.0).abs() < 1e-6);
    }

    #[test]
    fn rounded_boxes() {
        let hull = shape(
            "hull() for (x = [0, 20], y = [0, 10]) translate([x, y, 0]) \
             cylinder(r = 3, h = 5, $fn = 32);",
        );
        let offset =
            shape("linear_extrude(5) offset(r = 3, $fn = 32) square([20, 10], center = true);");
        for rounded in [&hull, &offset] {
            assert_eq!(faces(rounded), [6, 4, 0]);
            assert_eq!(edges(rounded), [16, 8, 0]);
            assert!(radii(rounded).iter().all(|r| (r - 3.0).abs() < 1e-3));
        }
        // Rounded in every direction: 12 edges and 8 corners.
        let all = shape("minkowski() { cube([20, 10, 5]); sphere(2, $fn = 32); }");
        assert_eq!(faces(&all), [6, 12, 8]);
    }

    #[test]
    fn flush_cubes_keep_their_own_faces() {
        let code = "cube(10);\ntranslate([10, 0, 0]) cube(10);";
        let cubes = shape(code);
        assert_eq!((faces(&cubes), edges(&cubes)), ([10, 0, 0], [20, 0, 0]));
        // Copies made by the same code too.
        let copies = shape("for (i = [0 : 1]) translate([10 * i, 0, 0]) cube(10);");
        assert_eq!((faces(&copies), edges(&copies)), ([10, 0, 0], [20, 0, 0]));
        // Without labels, as in an STL file, they are one bar.
        let (mesh, _) = render(Path::new("model.scad"), code);
        assert_eq!(faces(&Shape::new(mesh, None)), [6, 0, 0]);
    }

    #[test]
    fn real_model() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/porta_carte.scad");
        let code = std::fs::read_to_string(&path).expect("example");
        let (mesh, labels) = render(&path, &code);
        let model = Shape::new(mesh, Some(labels));
        // Rounded corners of the box (RC) and of the lid (RC + EST). The
        // latter are rounded twice: the corners of the second polygon are on
        // a circle slightly smaller than the nominal one.
        for expected in [3.0, 5.25] {
            let found = radii(&model)
                .iter()
                .filter(|r| (*r - expected).abs() < 3e-3)
                .count();
            assert!(found >= 4, "radius {expected}: {found}");
        }
        let total: f64 = model.topology.faces().iter().map(|f| f.area).sum();
        assert!((total - model.mesh.surface_area()).abs() < 1e-6 * total);
        let triangles: usize = model
            .topology
            .faces()
            .iter()
            .map(|f| f.triangles.len())
            .sum();
        assert_eq!(triangles, model.mesh.triangle_count());
    }

    fn down(x: f64, y: f64) -> PickRay {
        PickRay {
            origin: DVec3::new(x, y, 100.0),
            direction: -DVec3::Z,
            point_size: 0.1,
            point_growth: 0.0,
        }
    }

    #[test]
    fn clicks_select_and_measure() {
        let mut elements = Elements {
            mode: PickMode::Face,
            ..Default::default()
        };
        assert_eq!(elements.click(&down(5.0, 5.0), false, 2), Click::NotReady);
        // A step: two horizontal faces, 10 mm apart.
        elements.shape = Some(shape("cube([10, 10, 20]);\ncube([30, 10, 10]);"));
        assert!(matches!(
            elements.click(&down(5.0, 5.0), false, 2),
            Click::Selected { .. }
        ));
        assert_eq!(elements.measures.len(), 1);
        assert_eq!(elements.measures[0].title, "Flat face");
        assert!(
            elements.measures[0]
                .rows
                .contains(&("Area", "100 mm²".to_string()))
        );
        assert!(matches!(
            elements.click(&down(20.0, 5.0), true, 2),
            Click::Selected { .. }
        ));
        assert_eq!(elements.selected.len(), 2);
        let (first, second) = (elements.measures[0].datum, elements.measures[1].datum);
        assert_eq!(
            between(first, second),
            [
                ("Distance", "10 mm".to_string()),
                ("Angle", "0°".to_string())
            ]
        );
        // Beside the model: Shift keeps the selection.
        assert_eq!(elements.click(&down(50.0, 50.0), true, 2), Click::Unchanged);
        assert_eq!(elements.click(&down(50.0, 50.0), false, 2), Click::Cleared);
        assert!(!elements.has_selection());

        elements.mode = PickMode::Edge;
        // 0.3 mm from the edge at x = 30: 3 points.
        assert!(matches!(
            elements.click(&down(29.7, 5.0), false, 2),
            Click::Selected { .. }
        ));
        assert_eq!(elements.measures[0].title, "Straight edge");
        assert_eq!(elements.measures[0].rows[0], ("Length", "10 mm".into()));
        // Tools can ask for more than two; the last one is replaced beyond that.
        let revision = elements.picked().expect("picked").revision;
        for (x, y, count) in [(20.0, 0.3, 2), (20.0, 9.7, 3), (10.3, 5.0, 3)] {
            elements.click(&down(x, y), true, 3);
            assert_eq!(elements.picked().expect("picked").selected.len(), count);
        }
        assert_eq!(elements.picked().expect("picked").revision, revision + 3);
        // The middle of the face is far from every edge.
        elements.hover(Some(down(5.0, 5.0)));
        assert_eq!(elements.hovered, None);
        elements.hover(Some(down(0.2, 5.0)));
        assert!(elements.hovered.is_some() && elements.hover_changed);
        elements.hover(None);
        assert_eq!(elements.hovered, None);
    }

    #[test]
    fn selection_survives_a_new_version_of_the_model() {
        let code = "cube([10, 10, 20]);\ntranslate([20, 0, 0]) cube(10);";
        let select = |mode: PickMode, x: f64, y: f64| {
            let mut elements = Elements {
                mode,
                shape: Some(shape(code)),
                ..Default::default()
            };
            let click = elements.click(&down(x, y), false, 2);
            assert!(matches!(click, Click::Selected { .. }));
            elements
        };
        // The second cube becomes the first object, 5 mm higher and turned.
        let motion = DMat4::from_translation(DVec3::new(0.0, 0.0, 5.0));
        let newer = "translate([20, 0, 5]) cube(10);\ncube([10, 10, 20]);";
        let follow = |object: u32| (object == 1).then_some((0, motion));
        for mode in [PickMode::Face, PickMode::Edge] {
            let mut elements = select(mode, 29.8, 5.0);
            elements.model_updated(follow);
            assert!(!elements.has_selection());
            // One more change before the analysis is finished.
            elements.model_updated(|object| Some((object, DMat4::IDENTITY)));
            elements.shape = Some(shape(newer));
            assert!(!elements.recover());
            assert_eq!(elements.selected.len(), 1);
            let trace = elements
                .shape
                .as_ref()
                .and_then(|s| s.trace(mode, elements.selected[0]))
                .expect("trace");
            let (x, direction) = match mode {
                PickMode::Edge => (30.0, trace.direction.y.abs()),
                _ => (25.0, trace.direction.z),
            };
            assert!(trace.point.abs_diff_eq(DVec3::new(x, 5.0, 15.0), 1e-9));
            assert!((direction - 1.0).abs() < 1e-9);
        }
        // The object is gone.
        let mut elements = select(PickMode::Face, 5.0, 5.0);
        elements.model_updated(follow);
        elements.shape = Some(shape(newer));
        elements.recover();
        assert!(!elements.has_selection());
    }

    #[test]
    fn distances_and_angles() {
        let plane = |origin: DVec3, normal: DVec3| Datum::Plane { origin, normal };
        let axis = |origin: DVec3, axis: DVec3| Datum::Axis { origin, axis };
        let row = |name: &'static str, value: &str| (name, value.to_string());
        assert_eq!(
            between(plane(DVec3::ZERO, DVec3::Z), plane(DVec3::X, DVec3::X)),
            [row("Angle", "90°")]
        );
        // Opposite faces of a plate are parallel.
        assert_eq!(
            between(
                plane(DVec3::ZERO, -DVec3::Z),
                plane(DVec3::splat(3.5), DVec3::Z)
            ),
            [row("Distance", "3.5 mm"), row("Angle", "0°")]
        );
        assert_eq!(
            between(
                plane(DVec3::ZERO, DVec3::X),
                axis(DVec3::splat(4.0), DVec3::Z)
            ),
            [
                row("Distance to the axis", "4 mm"),
                row("Angle with the axis", "0°")
            ]
        );
        assert_eq!(
            between(
                axis(DVec3::ZERO, DVec3::Z),
                axis(DVec3::new(3.0, 4.0, 9.0), -DVec3::Z)
            ),
            [row("Distance between axes", "5 mm"), row("Angle", "0°")]
        );
        assert_eq!(
            between(Datum::Freeform, axis(DVec3::ZERO, DVec3::Z))[0].0,
            "Distance"
        );
        let cross = segment_distance([DVec3::ZERO, DVec3::X * 10.0], {
            [DVec3::new(5.0, -5.0, 2.0), DVec3::new(5.0, 5.0, 2.0)]
        });
        assert!((cross - 2.0).abs() < 1e-12);
        // Nearest at the end of both.
        let apart = segment_distance([DVec3::ZERO, DVec3::X], {
            [DVec3::new(4.0, 4.0, 0.0), DVec3::new(4.0, 9.0, 0.0)]
        });
        assert!((apart - 5.0).abs() < 1e-12);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(number(10.0), "10");
        assert_eq!(number(9.999_999), "10");
        assert_eq!(number(-0.000_01), "0");
        assert_eq!(number(2.25), "2.25");
        assert_eq!(number(100.0), "100");
    }
}
