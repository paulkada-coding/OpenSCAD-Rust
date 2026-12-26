//! Changes the numbers of a 2D shape of the object, on its own or inside an
//! extrusion: the size of a `square()`, the radius of a `circle()`, the points of
//! a `polygon()`.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Color32, DragValue, Key, Stroke};
use geometry::csg::SourceRef;
use geometry::glam::{DMat4, DVec2, DVec3};
use geometry::instance::{Drawing, DrawingShape, InstanceShape};
use geometry::{cos_degrees, sin_degrees};
use scad_syntax::TextRange;
use scad_syntax::edit::{
    ArgumentInfo, ArgumentKind, PointList, Slot, TextEdit, Transform, apply_edits, change_argument,
    change_points, find_argument, find_points, map_range, text_change, transform_statement,
};
use viewer::Viewport;

use super::gizmo::{Drag, Handle, HandleKind, snap};
use super::move_tool::dragged;
use super::push_pull::{check_value, describe_size};
use super::{
    Change, Code, Follow, Group, Icon, Object, Pointer, Target, Tool, action, math, millimeters,
    number_field,
};
use crate::selection::{Provenance, text_range};

const COLOR: Color32 = Color32::from_rgb(232, 128, 32);
/// Sizes cannot be smaller than this (millimeters).
const SMALLEST: f64 = 1e-3;
/// Sides of a circle painted over the view.
const SIDES: u32 = 64;
/// More shapes, or points, are not listed in the panel.
const MOST_LISTED: usize = 40;
const NO_SHAPES: &str = "There is no square(), circle() or polygon() of the open file in this \
                         object.";
const SIZES: [(Slot<'static>, &str); 2] = [
    (
        Slot {
            name: "size",
            element: Some(0),
        },
        "width",
    ),
    (
        Slot {
            name: "size",
            element: Some(1),
        },
        "height",
    ),
];

/// New numbers for a shape.
#[derive(Debug, Clone, PartialEq)]
struct Edited {
    shape: DrawingShape,
    /// How the shape moves in its own coordinates, to keep the opposite side
    /// where it is.
    shift: DVec2,
}

/// The shape being changed, as the code has it.
struct Shape {
    statement: TextRange,
    /// How many times the code makes it.
    copies: usize,
    original: DrawingShape,
    /// From its coordinates to where it is shown.
    placement: DMat4,
    numbers: Numbers,
}

/// What gives the shape its numbers.
enum Numbers {
    /// With the names of the sizes, for the user.
    Sizes(Vec<(Slot<'static>, &'static str, ArgumentInfo)>),
    Points(PointList),
}

type Known = Rc<Result<Shape, String>>;

#[derive(Default)]
pub struct EditDrawing {
    /// Which of the shapes of the object, and where the object begins in the
    /// text: it stays the same after a change.
    chosen: (usize, u32),
    edited: Option<Edited>,
    /// What there was when the drag began, until the change is made.
    before: Option<Option<Edited>>,
    /// The chosen shape: many frames ask for the same one.
    known: RefCell<Option<Known>>,
    /// The same, for painting.
    painted: Option<Known>,
}

/// The 2D shapes under an object that are written in the open file: one of the
/// copies of each.
fn shapes<'a>(object: &Object, code: &Code<'a>) -> Vec<(SourceRef, &'a Drawing)> {
    let provenance = code.provenance;
    let mut found: Vec<(SourceRef, &Drawing)> = Vec::new();
    for drawing in provenance.drawings() {
        if !provenance.is_under(drawing.occurrence, object.occurrence) {
            continue;
        }
        let Some(occurrence) = provenance.occurrence(drawing.occurrence) else {
            continue;
        };
        let source = occurrence.source;
        if provenance.is_in(source, code.path) && found.iter().all(|(s, _)| *s != source) {
            found.push((source, drawing));
        }
    }
    found
}

/// Where a shape is shown: in a `rotate_extrude()`, upright where the turn
/// begins.
fn placement(drawing: &Drawing, provenance: &Provenance) -> DMat4 {
    let around = provenance.instances().iter().find_map(|i| match i.shape {
        InstanceShape::RotateExtrude { start, .. }
            if provenance.is_under(drawing.occurrence, i.occurrence) =>
        {
            Some((i.placement, start))
        }
        _ => None,
    });
    match around {
        Some((m, start)) if math::is_invertible(&m) => {
            m * math::upright(start) * m.inverse() * drawing.placement
        }
        _ => drawing.placement,
    }
}

impl Shape {
    fn new(source: SourceRef, drawing: &Drawing, code: &Code<'_>) -> Result<Self, String> {
        if drawing.resized {
            return Err("The size of this shape is decided by a resize() around it.".into());
        }
        let placement = placement(drawing, code.provenance);
        if !math::is_invertible(&placement) {
            return Err("The shape is flattened by the code around it.".into());
        }
        let statement = text_range(source);
        let find = |slot: Slot<'static>, label: &'static str, value: f64| {
            let info = find_argument(code.text, statement, slot).map_err(|err| err.to_string())?;
            check_value(&info, value)?;
            Ok::<_, String>((slot, label, info))
        };
        let numbers = match &drawing.shape {
            DrawingShape::Square { size, .. } => Numbers::Sizes(
                SIZES
                    .into_iter()
                    .zip(size.to_array())
                    .map(|((slot, label), value)| find(slot, label, value))
                    .collect::<Result<_, _>>()?,
            ),
            DrawingShape::Circle { r } => {
                Numbers::Sizes(vec![find(Slot::number("r"), "radius", *r)?])
            }
            DrawingShape::Polygon { points, .. } => {
                let list =
                    find_points(code.text, statement, "points").map_err(|err| err.to_string())?;
                let same = |(point, written): (&DVec2, &[Option<f64>; 2])| {
                    let mut numbers = point.to_array().into_iter().zip(written);
                    numbers.all(|(used, written)| written.is_none_or(|w| (w - used).abs() < 1e-6))
                };
                if points.len() != list.points.len() || !points.iter().zip(&list.points).all(same) {
                    return Err("The points in the code are not those of the model.".into());
                }
                if list.points.iter().flatten().all(Option::is_none) {
                    return Err("The points of this polygon are made by formulas.".into());
                }
                Numbers::Points(list)
            }
        };
        let provenance = code.provenance;
        let copies = provenance
            .drawings()
            .iter()
            .filter_map(|d| provenance.occurrence(d.occurrence))
            .filter(|o| o.source == source)
            .count();
        Ok(Self {
            statement,
            copies,
            original: drawing.shape.clone(),
            placement,
            numbers,
        })
    }

    /// Whether a coordinate of a point is a number in the code.
    fn is_number(&self, point: usize, axis: usize) -> bool {
        match &self.numbers {
            Numbers::Points(list) => list.points[point][axis].is_some(),
            Numbers::Sizes(_) => false,
        }
    }

    fn at(&self, p: DVec2) -> DVec3 {
        self.placement.transform_point3(p.extend(0.0))
    }

    /// The sizes that change, with the difference.
    fn changes(&self, edited: &Edited) -> Vec<(usize, f64)> {
        let (old, new) = match (&self.original, &edited.shape) {
            (DrawingShape::Square { size: old, .. }, DrawingShape::Square { size: new, .. }) => {
                (old.to_array().to_vec(), new.to_array().to_vec())
            }
            (DrawingShape::Circle { r: old }, DrawingShape::Circle { r: new }) => {
                (vec![*old], vec![*new])
            }
            _ => return Vec::new(),
        };
        let differences = old.iter().zip(new).map(|(old, new)| new - old);
        differences
            .enumerate()
            .filter(|(_, by)| by.abs() > 1e-9)
            .collect()
    }

    /// The edits that give the shape its new numbers.
    fn edits(&self, edited: &Edited, text: &str) -> Result<Vec<TextEdit>, String> {
        let message = |err: scad_syntax::edit::EditError| err.to_string();
        let mut edits = match (&self.numbers, &self.original, &edited.shape) {
            (
                Numbers::Points(_),
                DrawingShape::Polygon { points: old, .. },
                DrawingShape::Polygon { points: new, .. },
            ) => {
                let changes: Vec<(usize, [Option<f64>; 2])> = old
                    .iter()
                    .zip(new)
                    .enumerate()
                    .filter(|(_, (old, new))| old != new)
                    .map(|(index, (old, new))| {
                        let changed =
                            [0, 1].map(|axis| (old[axis] != new[axis]).then_some(new[axis]));
                        (index, changed)
                    })
                    .collect();
                change_points(text, self.statement, "points", &changes).map_err(message)?
            }
            (Numbers::Sizes(sizes), ..) => match self.changes(edited).as_slice() {
                [] => Vec::new(),
                [(index, by)] => {
                    change_argument(text, self.statement, sizes[*index].0, *by).map_err(message)?
                }
                [(_, width), (_, height), ..] => self.both_sizes(sizes, *width, *height, text)?,
            },
            _ => Vec::new(),
        };
        if edited.shift != DVec2::ZERO {
            let movement = Transform::Translate([edited.shift.x, edited.shift.y, 0.0]);
            edits.extend(transform_statement(text, self.statement, &movement).map_err(message)?);
        }
        // Two sizes given by the same variable cannot change differently.
        apply_edits(text, &edits).map_err(message)?;
        Ok(edits)
    }

    /// Changes the width and the height of a square, which may be written as
    /// one number.
    fn both_sizes(
        &self,
        sizes: &[(Slot<'static>, &'static str, ArgumentInfo)],
        width: f64,
        height: f64,
        text: &str,
    ) -> Result<Vec<TextEdit>, String> {
        let message = |err: scad_syntax::edit::EditError| err.to_string();
        let statement = self.statement;
        let change = |slot: Slot<'static>, by: f64| {
            change_argument(text, statement, slot, by).map_err(message)
        };
        let info = &sizes[0].2;
        let missing = matches!(info.kind, ArgumentKind::Missing { .. });
        if !info.shared && !missing {
            let mut edits = change(sizes[0].0, width)?;
            edits.extend(change(sizes[1].0, height)?);
            return Ok(edits);
        }
        if info.shared && (width - height).abs() < 1e-9 {
            return change(Slot::number("size"), width);
        }
        if !missing && !matches!(info.kind, ArgumentKind::Literal { .. }) {
            return Err(
                "The width and the height are the same number in the code: change one at a time."
                    .into(),
            );
        }
        // The first change writes the two numbers, the second finds its own.
        let first = change(sizes[0].0, width)?;
        let half = apply_edits(text, &first).map_err(message)?;
        let moved = map_range(statement, &first).ok_or("The code cannot be changed here.")?;
        let second = change_argument(&half, moved, sizes[1].0, height).map_err(message)?;
        let whole = apply_edits(&half, &second).map_err(message)?;
        Ok(text_change(text, &whole))
    }

    /// What will change in the code, for the user.
    fn describe(&self, edited: &Edited) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        match &self.numbers {
            Numbers::Sizes(sizes) => {
                let values = match &self.original {
                    DrawingShape::Square { size, .. } => size.to_array().to_vec(),
                    DrawingShape::Circle { r } => vec![*r],
                    DrawingShape::Polygon { .. } => Vec::new(),
                };
                let changes = self.changes(edited);
                for &(index, by) in &changes {
                    let (_, label, info) = &sizes[index];
                    let mut info = info.clone();
                    // Both change: neither stays as it is.
                    info.shared &= changes.len() == 1;
                    for line in describe_size(label, values[index], &info, by * info.factor) {
                        if !lines.contains(&line) {
                            lines.push(line);
                        }
                    }
                }
            }
            Numbers::Points(list) => {
                if let Some((name, uses)) = &list.variable
                    && *uses > 1
                {
                    lines.push(format!(
                        "{name} is also used elsewhere: it changes there too."
                    ));
                }
            }
        }
        if edited.shift != DVec2::ZERO {
            lines.push("The shape also moves, so that the opposite side stays where it is.".into());
        }
        if self.copies > 1 {
            lines.push(format!(
                "This code makes {} copies: all of them change.",
                self.copies
            ));
        }
        lines
    }

    /// The numbers of a shape, to be typed. Returns whether Enter was pressed.
    fn fields(&self, ui: &mut egui::Ui, edited: &mut Edited) -> bool {
        let mut entered = false;
        let mut length = |ui: &mut egui::Ui, label: &str, value: &mut f64| {
            ui.horizontal(|ui| {
                ui.label(label);
                let field = millimeters(DragValue::new(value)).range(SMALLEST..=1e6);
                entered |= number_field(ui, field);
            });
        };
        match &mut edited.shape {
            DrawingShape::Square { size, .. } => {
                length(ui, "Width", &mut size.x);
                length(ui, "Height", &mut size.y);
            }
            DrawingShape::Circle { r } => {
                // As it is written.
                let factor = match &self.numbers {
                    Numbers::Sizes(sizes) => sizes[0].2.factor,
                    Numbers::Points(_) => 1.0,
                };
                let shown = *r * factor;
                let mut value = shown;
                let label = if factor == 2.0 { "Diameter" } else { "Radius" };
                length(ui, label, &mut value);
                if value != shown {
                    *r = value / factor;
                }
            }
            DrawingShape::Polygon { points, .. } => {
                if points.len() > MOST_LISTED {
                    ui.weak(format!("A polygon with {} points", points.len()));
                    return false;
                }
                for (index, point) in points.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!("{index}"));
                            for axis in 0..2 {
                                let is_number = self.is_number(index, axis);
                                let value = &mut point[axis];
                                ui.add_enabled_ui(is_number, |ui| {
                                    entered |= number_field(ui, millimeters(DragValue::new(value)));
                                });
                            }
                        });
                    });
                }
            }
        }
        entered
    }
}

/// The direction the side of a square with this handle goes in.
fn outward(handle: usize) -> DVec2 {
    let axis = if handle.is_multiple_of(2) {
        DVec2::X
    } else {
        DVec2::Y
    };
    if handle < 2 { axis } else { -axis }
}

/// The lower corner of a square.
fn lowest(size: DVec2, center: bool) -> DVec2 {
    if center { -size / 2.0 } else { DVec2::ZERO }
}

impl EditDrawing {
    /// Which shape of the object is chosen.
    fn index(&self, object: &Object, count: usize) -> usize {
        let (index, start) = self.chosen;
        if start == u32::from(object.statement.start()) && index < count {
            index
        } else {
            0
        }
    }

    fn shape(&self, target: &Target<'_>) -> Result<Known, String> {
        if let Some(known) = &*self.known.borrow() {
            return Ok(Rc::clone(known));
        }
        let object = target.object()?;
        let code = target.code.ok_or(NO_SHAPES)?;
        let shapes = shapes(object, &code);
        let (source, drawing) = shapes
            .get(self.index(object, shapes.len()))
            .ok_or(NO_SHAPES)?;
        let known = Rc::new(Shape::new(*source, drawing, &code));
        *self.known.borrow_mut() = Some(Rc::clone(&known));
        Ok(known)
    }

    fn edited(&self, shape: &Shape) -> Edited {
        self.edited.clone().unwrap_or_else(|| Edited {
            shape: shape.original.clone(),
            shift: DVec2::ZERO,
        })
    }

    /// Lets the user choose one of the shapes of the object.
    fn choice(&mut self, ui: &mut egui::Ui, object: &Object, code: &Code<'_>) {
        let shapes = shapes(object, code);
        if shapes.len() < 2 {
            return;
        }
        let current = self.index(object, shapes.len());
        ui.label("Shape:");
        for (index, (source, _)) in shapes.iter().enumerate().take(MOST_LISTED) {
            let Some(location) = code.provenance.location(*source) else {
                continue;
            };
            let text = egui::RichText::new(location.summary()).monospace();
            let button = egui::Button::selectable(index == current, text).truncate();
            if ui.add(button).clicked() && index != current {
                self.chosen = (index, object.statement.start().into());
                self.reset();
            }
        }
        if shapes.len() > MOST_LISTED {
            ui.weak("To change the others, select their part of the object.");
        }
        ui.add_space(4.0);
    }
}

impl Tool for EditDrawing {
    fn label(&self) -> &'static str {
        "Edit drawing"
    }

    fn icon(&self) -> Icon {
        Icon::EditDrawing
    }

    fn group(&self) -> Group {
        Group::Sketch
    }

    fn hint(&self) -> &'static str {
        "Change the squares, circles and polygons the object is made from"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::G)
    }

    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        let object = target.object()?;
        let code = target.code.ok_or(NO_SHAPES)?;
        let provenance = code.provenance;
        let any = provenance.drawings().iter().any(|d| {
            provenance.is_under(d.occurrence, object.occurrence)
                && provenance
                    .occurrence(d.occurrence)
                    .is_some_and(|o| provenance.is_in(o.source, code.path))
        });
        if any { Ok(()) } else { Err(NO_SHAPES.into()) }
    }

    fn reset(&mut self) {
        self.edited = None;
        self.before = None;
        self.known.take();
        self.painted = None;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        if let (Ok(object), Some(code)) = (target.object(), &target.code) {
            self.choice(ui, object, code);
        }
        let known = match self.shape(target) {
            Ok(known) => known,
            Err(reason) => {
                ui.weak(reason);
                return false;
            }
        };
        let shape = match &*known {
            Ok(shape) => shape,
            Err(reason) => {
                ui.weak(reason);
                return false;
            }
        };
        let mut edited = self.edited(shape);
        let old = edited.clone();
        let entered = shape.fields(ui, &mut edited);
        if edited != old {
            self.edited = Some(edited.clone());
        }
        ui.weak(match shape.numbers {
            Numbers::Sizes(_) => "Drag the arrows, or type. Steps of 1 mm; with Ctrl, of 0.1 mm.",
            Numbers::Points(_) => "Drag the points, or type. Steps of 1 mm; with Ctrl, of 0.1 mm.",
        });
        ui.add_space(4.0);
        let ready = edited.shape != shape.original;
        if ready {
            for line in shape.describe(&edited) {
                ui.label(line);
            }
        }
        let clicked = action(ui, ready, "Apply").clicked();
        let apply = clicked || (entered && ready);
        if apply {
            // Not the end of a drag.
            self.before = None;
        }
        apply
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        let Ok(known) = self.shape(target) else {
            return Vec::new();
        };
        let Ok(shape) = &*known else {
            return Vec::new();
        };
        let edited = self.edited(shape);
        let arrow = |at: DVec2, direction: DVec2| Handle {
            kind: HandleKind::Arrow,
            origin: shape.at(at + edited.shift),
            axis: shape
                .placement
                .transform_vector3(direction.extend(0.0))
                .normalize_or_zero(),
            color: COLOR,
        };
        match &edited.shape {
            DrawingShape::Square { size, center } => {
                let middle = lowest(*size, *center) + *size / 2.0;
                (0..4)
                    .map(|i| arrow(middle + outward(i) * *size / 2.0, outward(i)))
                    .collect()
            }
            DrawingShape::Circle { r } => vec![arrow(DVec2::X * *r, DVec2::X)],
            DrawingShape::Polygon { points, .. } => {
                let across = |axis: DVec3| shape.placement.transform_vector3(axis);
                let normal = across(DVec3::X).cross(across(DVec3::Y)).normalize_or_zero();
                points
                    .iter()
                    .map(|p| Handle {
                        kind: HandleKind::Point,
                        origin: shape.at(*p),
                        axis: normal,
                        color: COLOR,
                    })
                    .collect()
            }
        }
    }

    fn drag(&mut self, handle: usize, drag: &Drag, target: &Target<'_>) {
        let Ok(known) = self.shape(target) else {
            return;
        };
        let Ok(shape) = &*known else {
            return;
        };
        if drag.started {
            self.before = Some(self.edited.clone());
        }
        let mut edited = match &self.before {
            Some(Some(before)) => before.clone(),
            _ => Edited {
                shape: shape.original.clone(),
                shift: DVec2::ZERO,
            },
        };
        // Millimeters of the model for one of the shape.
        let scale = |direction: DVec2| {
            let along = direction.extend(0.0);
            shape.placement.transform_vector3(along).length()
        };
        let grown = |old: f64, direction: DVec2| {
            let new = old + dragged(0.0, drag) / scale(direction);
            // A drag that goes nowhere changes nothing.
            if drag.amount == 0.0 {
                old
            } else {
                snap(new, 1e-6).max(SMALLEST)
            }
        };
        match &mut edited.shape {
            DrawingShape::Square { size, center } => {
                let (direction, axis) = (outward(handle), handle % 2);
                let old = size[axis];
                size[axis] = grown(old, direction);
                let by = size[axis] - old;
                if *center {
                    edited.shift += direction * by / 2.0;
                } else if handle >= 2 {
                    edited.shift += direction * by;
                }
            }
            DrawingShape::Circle { r } => *r = grown(*r, DVec2::X),
            DrawingShape::Polygon { points, .. } => {
                let inverse = shape.placement.inverse();
                let moved = inverse.transform_vector3(drag.moved).truncate();
                let step = if drag.fine { 0.1 } else { 1.0 };
                let Some(point) = points.get_mut(handle) else {
                    return;
                };
                for axis in 0..2 {
                    let by = snap(moved[axis], step);
                    if by != 0.0 && shape.is_number(handle, axis) {
                        point[axis] = snap(point[axis] + by, 1e-6);
                    }
                }
            }
        }
        self.edited = Some(edited).filter(|e| e.shape != shape.original);
    }

    fn drag_cancelled(&mut self) {
        // Refused numbers that were typed stay, to be corrected.
        if let Some(before) = self.before.take() {
            self.edited = before;
        }
    }

    fn pointer(&mut self, _pointer: &Pointer<'_>, target: &Target<'_>) {
        self.painted = self.shape(target).ok();
    }

    fn paint(&self, painter: &egui::Painter, viewport: &Viewport) {
        let Some(Ok(shape)) = self.painted.as_deref() else {
            return;
        };
        let edited = self.edited(shape);
        let stroke = Stroke::new(2.0, COLOR);
        for line in outlines(&edited.shape) {
            let on_screen = |p: &DVec2| viewport.project(shape.at(*p + edited.shift));
            for (a, b) in line.iter().zip(line.iter().cycle().skip(1)) {
                if let (Some(a), Some(b)) = (on_screen(a), on_screen(b)) {
                    painter.line_segment([a, b], stroke);
                }
            }
        }
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        let known = self.shape(target)?;
        let shape = (*known).as_ref().map_err(Clone::clone)?;
        let edits = shape.edits(&self.edited(shape), text)?;
        // A movement may be written around the selected object.
        let start = object.statement.start();
        let around = edits
            .iter()
            .any(|e| e.range.is_empty() && e.range.start() == start);
        Ok(Change {
            edits,
            follow: if around {
                Follow::Around(object.statement)
            } else {
                Follow::Statement(object.statement)
            },
            copies: shape.copies,
            done: match shape.original {
                DrawingShape::Square { .. } => "Changed the size of a square",
                DrawingShape::Circle { .. } => "Changed the size of a circle",
                DrawingShape::Polygon { .. } => "Moved a point of a polygon",
            }
            .into(),
        })
    }
}

/// The closed lines of a shape.
fn outlines(shape: &DrawingShape) -> Vec<Vec<DVec2>> {
    match shape {
        DrawingShape::Square { size, center } => {
            let low = lowest(*size, *center);
            let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
            vec![
                corners
                    .iter()
                    .map(|&(x, y)| low + *size * DVec2::new(x, y))
                    .collect(),
            ]
        }
        DrawingShape::Circle { r } => vec![
            (0..SIDES)
                .map(|i| 360.0 * f64::from(i) / f64::from(SIDES))
                .map(|angle| DVec2::new(cos_degrees(angle), sin_degrees(angle)) * *r)
                .collect(),
        ],
        DrawingShape::Polygon {
            points,
            paths: None,
        } => vec![points.clone()],
        DrawingShape::Polygon {
            points,
            paths: Some(paths),
        } => paths
            .iter()
            .map(|path| {
                path.iter()
                    .filter_map(|&i| points.get(i).copied())
                    .collect()
            })
            .collect(),
    }
}

#[cfg(test)]
impl EditDrawing {
    /// Works on the shape with this index in the object.
    pub fn on(index: usize, object: &Object) -> Self {
        Self {
            chosen: (index, object.statement.start().into()),
            ..Self::default()
        }
    }

    /// New numbers, as if they were typed.
    pub fn typed(mut self, shape: DrawingShape) -> Self {
        self.edited = Some(Edited {
            shape,
            shift: DVec2::ZERO,
        });
        self
    }

    pub fn description(&self, target: &Target<'_>) -> Vec<String> {
        let known = self.shape(target).expect("shape");
        let shape = (*known).as_ref().expect("usable shape");
        shape.describe(&self.edited(shape))
    }
}
