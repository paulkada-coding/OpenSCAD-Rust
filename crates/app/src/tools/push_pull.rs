//! Pulls a face out of the object or pushes it in: a size of the shape in the
//! code changes or, for the faces that have none, a new piece is added or cut
//! away.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Color32, DragValue, Key};
use geometry::Mesh;
use geometry::glam::{DMat4, DVec3};
use geometry::instance::{Instance, InstanceShape, Side};
use geometry::topology::FaceKind;
use scad_syntax::TextRange;
use scad_syntax::edit::{
    ArgumentInfo, ArgumentKind, BooleanOp, Slot, TextEdit, Transform, change_argument,
    find_argument, format_number, insert_statement_after, last_object_in, transform_statement,
    wrap_in_boolean,
};

use super::gizmo::{Drag, Handle, HandleKind};
use super::move_tool::dragged;
use super::{
    Change, Code, Follow, Group, Icon, Preview, Target, Tool, action, millimeters, number_field,
    outline,
};
use crate::elements::{PickMode, Picked};
use crate::selection::{Link, Selection, text_range};

const COLOR: Color32 = Color32::from_rgb(232, 128, 32);
/// Sizes cannot become smaller than this (millimeters).
const SMALLEST: f64 = 1e-3;
const NO_SIZE: &str = "This face has no size of its own in the code.";
const CLICK_A_FACE: &str = "Click a flat face, or the side of a cylinder.";

/// What is known about the selected face, with the revision of the selection.
type Known = (u64, Rc<Result<Face, String>>);

#[derive(Default)]
pub struct PushPull {
    /// Out of the object when positive.
    distance: f64,
    /// The distance when the drag began.
    before: f64,
    /// Selection for which a new piece is preferred to a change of size.
    as_piece: Option<u64>,
    known: RefCell<Option<Known>>,
}

/// The selected face, and the ways to pull it.
struct Face {
    /// Where the arrow is.
    origin: DVec3,
    /// Unit vector out of the material.
    normal: DVec3,
    triangles: Vec<[DVec3; 3]>,
    /// Its border, for flat faces.
    border: Vec<Vec<DVec3>>,
    /// Changes a size of its shape.
    resize: Result<Resize, String>,
    /// Adds a piece to this statement, or cuts it away.
    piece: Result<TextRange, String>,
}

/// A change of the size that decides where a face is.
struct Resize {
    /// The code of the shape.
    statement: TextRange,
    copies: usize,
    /// The numbers to change: two for a cylinder with both radii.
    sizes: Vec<(Slot<'static>, ArgumentInfo)>,
    /// What the number is, for the user.
    label: &'static str,
    value: f64,
    /// How much it grows for a millimeter of distance.
    per_mm: f64,
    /// How the object moves in its own coordinates for each unit of size, to
    /// keep the opposite side where it is.
    shift: DVec3,
    motion: Motion,
}

/// How the points of the face move in the model.
enum Motion {
    /// By this vector for each millimeter of distance.
    Along(DVec3),
    /// Away from the axis of a cylinder with this placement.
    Radial(DMat4),
}

impl PushPull {
    /// `None` when no face is selected.
    fn face(&self, target: &Target<'_>) -> Option<Rc<Result<Face, String>>> {
        let picked = target.elements.filter(|p| p.mode == PickMode::Face)?;
        let code = target.code?;
        // Every frame asks several times.
        let known = self.known.borrow().clone();
        if let Some((_, face)) = known.filter(|(revision, _)| *revision == picked.revision) {
            return Some(face);
        }
        let face = Rc::new(Face::new(&picked, &code));
        *self.known.borrow_mut() = Some((picked.revision, Rc::clone(&face)));
        Some(face)
    }

    fn prefers_piece(&self, target: &Target<'_>) -> bool {
        let revision = target.elements.map(|p| p.revision);
        revision.is_some() && self.as_piece == revision
    }
}

impl Tool for PushPull {
    fn label(&self) -> &'static str {
        "Push/Pull"
    }

    fn icon(&self) -> Icon {
        Icon::PushPull
    }

    fn group(&self) -> Group {
        Group::Modify
    }

    fn hint(&self) -> &'static str {
        "Pull a face out of the object, or push it in"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::P)
    }

    fn pick_mode(&self) -> PickMode {
        PickMode::Face
    }

    fn most_elements(&self) -> usize {
        1
    }

    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        match self.face(target).as_deref() {
            None => Ok(()),
            Some(Err(reason)) => Err(reason.clone()),
            Some(Ok(face)) => face.availability(),
        }
    }

    fn reset(&mut self) {
        self.distance = 0.0;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        let known = self.face(target);
        let Some(Ok(face)) = known.as_deref() else {
            ui.weak(CLICK_A_FACE);
            return false;
        };
        let mut entered = false;
        ui.horizontal(|ui| {
            ui.label("Distance:");
            entered = number_field(ui, millimeters(DragValue::new(&mut self.distance)));
        });
        ui.weak("Dragging goes by 1 mm; with Ctrl, by 0.1 mm.");

        if face.resize.is_ok() && face.piece.is_ok() {
            let mut as_piece = self.prefers_piece(target);
            if ui
                .checkbox(&mut as_piece, "Add a new piece instead")
                .on_hover_text("Leave the size of the shape as it is")
                .changed()
            {
                let revision = target.elements.map(|p| p.revision);
                self.as_piece = revision.filter(|_| as_piece);
            }
        }
        ui.add_space(4.0);
        for line in face.describe(self.distance, self.prefers_piece(target)) {
            ui.label(line);
        }
        ui.add_space(4.0);
        let ready = self.distance != 0.0;
        let button = if self.distance < 0.0 { "Push" } else { "Pull" };
        action(ui, ready, button).clicked() || (entered && ready)
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        match self.face(target).as_deref() {
            Some(Ok(face)) => vec![Handle {
                kind: HandleKind::Arrow,
                origin: face.origin + face.normal * self.distance,
                axis: face.normal,
                color: COLOR,
            }],
            _ => Vec::new(),
        }
    }

    fn drag(&mut self, _handle: usize, drag: &Drag, _target: &Target<'_>) {
        if drag.started {
            self.before = self.distance;
        }
        self.distance = dragged(self.before, drag);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        if self.distance == 0.0 {
            return None;
        }
        let known = self.face(target)?;
        let face = (*known).as_ref().ok()?;
        let mesh = face.moved(self.distance, self.prefers_piece(target))?;
        Some(Preview::Mesh(mesh))
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let known = self.face(target).ok_or(CLICK_A_FACE)?;
        let face = (*known).as_ref().map_err(Clone::clone)?;
        if self.distance == 0.0 {
            return Ok(Change {
                edits: Vec::new(),
                follow: Follow::Nothing,
                copies: 1,
                done: String::new(),
            });
        }
        match face.resize(self.prefers_piece(target)) {
            Some(resize) => resize.change(self.distance, text),
            None => face.add_piece(self.distance, text),
        }
    }
}

/// The only selected face, and the code that made it.
pub(super) struct FaceCode<'a> {
    /// In `Topology::faces`.
    pub index: usize,
    /// Its largest triangle, the one with the most accurate direction.
    pub largest: usize,
    pub selection: Selection,
    pub instance: &'a Instance,
}

impl<'a> FaceCode<'a> {
    pub fn of(picked: &Picked<'_>, code: &Code<'a>) -> Result<Self, String> {
        const UNKNOWN: &str = "The code of this face is not known.";
        let &[index] = picked.selected else {
            return Err("Select one face only.".into());
        };
        let area = |t: u32| {
            let [a, b, c] = picked.mesh.triangle(t as usize);
            (b - a).cross(c - a).length_squared()
        };
        let largest = picked.topology.faces()[index]
            .triangles
            .iter()
            .copied()
            .max_by(|&a, &b| area(a).total_cmp(&area(b)))
            .ok_or(CLICK_A_FACE)? as usize;
        let provenance = code.provenance;
        let selection = provenance.select(largest).ok_or(UNKNOWN)?;
        let instance = provenance
            .instances()
            .get(selection.instance as usize)
            .ok_or(UNKNOWN)?;
        Ok(Self {
            index,
            largest,
            selection,
            instance,
        })
    }
}

impl Face {
    fn new(picked: &Picked<'_>, code: &Code<'_>) -> Result<Self, String> {
        let mesh = picked.mesh;
        let FaceCode {
            index,
            largest,
            selection,
            instance,
        } = FaceCode::of(picked, code)?;
        let face = &picked.topology.faces()[index];

        let (origin, normal, border) = match face.kind {
            FaceKind::Plane { origin, normal } => (
                origin,
                normal,
                outline::border(mesh, &face.triangles).unwrap_or_default(),
            ),
            FaceKind::Cylinder {
                origin,
                axis,
                radius,
            } => {
                let [a, b, c] = mesh.triangle(largest);
                let from_axis = (a + b + c) / 3.0 - origin;
                let across = (from_axis - axis * from_axis.dot(axis)).normalize_or_zero();
                let outside = mesh.face_normal(largest).dot(across).signum();
                (origin + across * radius, across * outside, Vec::new())
            }
            FaceKind::Other => {
                return Err("Only flat faces and the sides of cylinders can be pulled.".into());
            }
        };
        let is_flat = matches!(face.kind, FaceKind::Plane { .. });
        let resize = Resize::new(instance, &selection, code, origin, normal, is_flat);
        let piece = if !is_flat {
            Err("Only flat faces can be extended with a new piece.".into())
        } else if border.is_empty() {
            Err("The outline of this face is not closed.".into())
        } else {
            place_of_piece(instance, &selection, code)
        };
        Ok(Self {
            origin,
            normal,
            triangles: face
                .triangles
                .iter()
                .map(|&t| mesh.triangle(t as usize))
                .collect(),
            border,
            resize,
            piece,
        })
    }

    fn availability(&self) -> Result<(), String> {
        match (&self.resize, &self.piece) {
            // Of a curved face, the interesting reason is that of its size.
            (Err(reason), Err(_)) if self.border.is_empty() => Err(reason.clone()),
            (Err(_), Err(reason)) => Err(reason.clone()),
            _ => Ok(()),
        }
    }

    /// The change of size to make, unless a new piece is needed.
    fn resize(&self, as_piece: bool) -> Option<&Resize> {
        let resize = self.resize.as_ref().ok()?;
        (!as_piece || self.piece.is_err()).then_some(resize)
    }

    /// What will change, for the user.
    fn describe(&self, distance: f64, as_piece: bool) -> Vec<String> {
        if let Some(resize) = self.resize(as_piece) {
            return resize.describe(distance);
        }
        let mut lines = Vec::new();
        if let Err(reason) = &self.resize {
            lines.push(reason.clone());
        }
        let size = format_number(distance.abs());
        lines.push(if distance < 0.0 {
            format!("A piece {size} mm deep is cut away with a difference().")
        } else if distance > 0.0 {
            format!("A new piece {size} mm high is added with a union().")
        } else {
            "Pulling adds a new piece; pushing cuts one away.".into()
        });
        lines
    }

    /// The face after moving, with walls from where it was.
    fn moved(&self, distance: f64, as_piece: bool) -> Option<Mesh> {
        let movement = match self.resize(as_piece) {
            None => self.normal * distance,
            Some(resize) => {
                let size = resize.new_value(distance).ok()?;
                match &resize.motion {
                    Motion::Along(vector) => *vector * distance,
                    Motion::Radial(placement) => {
                        let inverse = placement.try_inverse()?;
                        let wider = size / resize.value;
                        let scale = DMat4::from_scale(DVec3::new(wider, wider, 1.0));
                        let motion = *placement * scale * inverse;
                        let triangles = self.triangles.iter();
                        return Some(Mesh::from_triangle_soup(
                            triangles.map(|t| t.map(|p| motion.transform_point3(p))),
                        ));
                    }
                }
            }
        };
        let mut soup: Vec<[DVec3; 3]> = self
            .triangles
            .iter()
            .map(|t| t.map(|p| p + movement))
            .collect();
        for line in &self.border {
            let next = line.iter().cycle().skip(1);
            for (&a, &b) in line.iter().zip(next) {
                soup.push([a, b, b + movement]);
                soup.push([a, b + movement, a + movement]);
            }
        }
        Some(Mesh::from_triangle_soup(soup))
    }

    fn add_piece(&self, distance: f64, text: &str) -> Result<Change, String> {
        let statement = self.piece.clone()?;
        let code = outline::piece(&self.border, self.normal, distance)
            .ok_or("The outline of this face is too thin.")?;
        let (op, call, done) = if distance > 0.0 {
            (BooleanOp::Union, "union", "Added a piece of")
        } else {
            (BooleanOp::Difference, "difference", "Cut away")
        };
        // One more object in the same operation, rather than another around it.
        let (beside, edits) = match last_object_in(text, statement, call) {
            Some(last) => (last, insert_statement_after(text, last, &code)),
            None => (statement, wrap_in_boolean(text, statement, op, &[&code])),
        };
        Ok(Change {
            edits: edits.map_err(|err| err.to_string())?,
            follow: Follow::Beside {
                statement: beside,
                moved: self.normal * distance,
            },
            // The piece is on the clicked face only.
            copies: 1,
            done: format!("{done} {} mm", format_number(distance.abs())),
        })
    }
}

/// The error of code that cannot be changed because of the file it is in.
fn in_open_file(link: &Link, code: &Code<'_>) -> Result<(), String> {
    if link.location.path == code.path {
        return Ok(());
    }
    let name = link.location.path.file_name();
    Err(format!(
        "This shape is made by the code of {}, not of the open file.",
        name.map_or_else(|| "another file".into(), |n| n.to_string_lossy())
    ))
}

/// The statement a new piece is added to: the whole object, as the open file
/// has it at its top level. There the coordinates are those of the model.
pub(super) fn place_of_piece(
    instance: &Instance,
    selection: &Selection,
    code: &Code<'_>,
) -> Result<TextRange, String> {
    let link = &selection.links[0];
    in_open_file(link, code)?;
    let provenance = code.provenance;
    let placement = provenance
        .occurrence_around(instance.occurrence, link.source)
        .and_then(|index| provenance.occurrence(index))
        .map(|occurrence| occurrence.placement);
    if !placement.is_some_and(|m| m.abs_diff_eq(DMat4::IDENTITY, 1e-9)) {
        return Err("The place of this object in the code is not known.".into());
    }
    Ok(text_range(link.source))
}

impl Resize {
    /// Looks for the size that decides where a face is. The error says why
    /// there is none.
    fn new(
        instance: &Instance,
        selection: &Selection,
        code: &Code<'_>,
        point: DVec3,
        normal: DVec3,
        is_flat: bool,
    ) -> Result<Self, String> {
        let hit = instance.locate(point, normal).ok_or(NO_SIZE)?;
        let up = match hit.side {
            Side::PosX | Side::PosY | Side::Top => 1.0,
            _ => -1.0,
        };
        let axis = match hit.side {
            Side::PosX | Side::NegX => 0,
            Side::PosY | Side::NegY => 1,
            _ => 2,
        };
        let is_end = matches!(hit.side, Side::Top | Side::Bottom);

        // The size, the direction it makes the face go in, and whether the
        // object is centered.
        let (slot, label, value, grows, center) = match instance.shape {
            InstanceShape::Cube { size, center } => (
                Slot::element("size", axis),
                ["X size", "Y size", "Z size"][axis],
                size[axis],
                DVec3::AXES[axis] * up,
                center,
            ),
            InstanceShape::Cylinder { h, center, .. } if is_end => {
                (Slot::number("h"), "height", h, DVec3::Z * up, center)
            }
            InstanceShape::LinearExtrude {
                height,
                direction,
                center,
                ..
            } if is_end => (
                Slot::number("height"),
                "height",
                height,
                direction * up,
                center,
            ),
            InstanceShape::Cylinder { r1, r2, .. } if r1 == r2 => {
                (Slot::number("r"), "radius", r1, DVec3::ZERO, false)
            }
            InstanceShape::Cylinder { .. } => {
                return Err("The two ends of this cone have their own sizes.".into());
            }
            _ => return Err(NO_SIZE.into()),
        };
        if instance.resized {
            return Err("The size of this shape is decided by a resize() around it.".into());
        }
        // The innermost code, where the shape is.
        let link = selection.links.last().ok_or(NO_SIZE)?;
        in_open_file(link, code)?;

        let placement = instance.placement;
        let inside = placement.inverse().transform_vector3(normal);
        let (per_mm, motion) = if grows == DVec3::ZERO {
            let across = DVec3::new(hit.normal.x, hit.normal.y, 0.0).normalize_or_zero();
            // The sides of a cylinder with few of them are nearer to the axis
            // than its radius.
            let nearer = if is_flat {
                hit.point.dot(across) / value
            } else {
                1.0
            };
            if nearer < 0.1 {
                return Err(NO_SIZE.into());
            }
            (inside.dot(across) / nearer, Motion::Radial(placement))
        } else {
            // The ends of a slanted extrusion are horizontal.
            let across = DVec3::AXES[axis] * up;
            let per_mm = inside.dot(across) / grows.dot(across);
            let along = placement.transform_vector3(grows * per_mm);
            (per_mm, Motion::Along(along))
        };
        if !per_mm.is_finite() || value <= 0.0 {
            return Err(NO_SIZE.into());
        }

        let statement = text_range(link.source);
        let find = |slot: Slot<'static>| {
            find_argument(code.text, statement, slot)
                .map(|info| (slot, info))
                .map_err(|err| err.to_string())
        };
        let sizes = match find(slot) {
            Ok(found) => vec![found],
            Err(_) if slot.name == "r" => {
                vec![find(Slot::number("r1"))?, find(Slot::number("r2"))?]
            }
            Err(reason) => return Err(reason),
        };
        for (_, info) in &sizes {
            check_value(info, value)?;
        }

        let provenance = code.provenance;
        let copies = provenance
            .instances()
            .iter()
            .filter(|i| {
                provenance
                    .occurrence(i.occurrence)
                    .is_some_and(|o| o.source == link.source)
            })
            .count();
        let shift = if center {
            grows / 2.0
        } else if up < 0.0 {
            grows
        } else {
            DVec3::ZERO
        };
        Ok(Self {
            statement,
            copies: copies.max(1),
            sizes,
            label,
            value,
            per_mm,
            shift,
            motion,
        })
    }

    /// The size after moving the face.
    fn new_value(&self, distance: f64) -> Result<f64, String> {
        let value = self.value + distance * self.per_mm;
        if value >= SMALLEST {
            Ok(value)
        } else {
            Err(format!(
                "Nothing would be left of the shape: its {} is {}.",
                self.label,
                format_number(self.value)
            ))
        }
    }

    fn change(&self, distance: f64, text: &str) -> Result<Change, String> {
        self.new_value(distance)?;
        let by = distance * self.per_mm;
        let mut edits: Vec<TextEdit> = Vec::new();
        for (slot, _) in &self.sizes {
            let more =
                change_argument(text, self.statement, *slot, by).map_err(|err| err.to_string())?;
            // The same variable may give both radii.
            let new: Vec<TextEdit> = more.into_iter().filter(|e| !edits.contains(e)).collect();
            edits.extend(new);
        }
        if !edits.is_empty() && self.shift != DVec3::ZERO {
            let movement = Transform::Translate((self.shift * by).to_array());
            let placed = transform_statement(text, self.statement, &movement)
                .map_err(|err| err.to_string())?;
            edits.extend(placed);
        }
        Ok(Change {
            edits,
            follow: Follow::Statement(self.statement),
            copies: self.copies,
            done: format!(
                "{} the face by {} mm",
                if distance < 0.0 { "Pushed" } else { "Pulled" },
                format_number(distance.abs())
            ),
        })
    }

    fn describe(&self, distance: f64) -> Vec<String> {
        let by = distance * self.per_mm;
        let mut lines: Vec<String> = Vec::new();
        for (_, info) in &self.sizes {
            for line in describe_size(self.label, self.value, info, by * info.factor) {
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
        }
        if self.shift != DVec3::ZERO {
            lines
                .push("The object also moves, so that the opposite side stays where it is.".into());
        }
        if self.copies > 1 {
            lines.push(format!(
                "This code makes {} copies: all of them change.",
                self.copies
            ));
        }
        if let Err(reason) = self.new_value(distance) {
            lines.push(reason);
        }
        lines
    }
}

/// What happens in the code to a number whose value is `value`, for the user.
/// `change` is in the unit of what is written: a diameter changes by twice as
/// much as the radius.
pub(super) fn describe_size(
    label: &str,
    value: f64,
    info: &ArgumentInfo,
    change: f64,
) -> Vec<String> {
    let new = |name: &str, old: f64| {
        let (old, new) = (format_number(old), format_number(old + change));
        if old == new {
            format!("{name} = {old}")
        } else {
            format!("{name} = {old} → {new}")
        }
    };
    let difference = || {
        let amount = format_number(change.abs());
        if amount == "0" {
            return String::new();
        }
        let sign = if change < 0.0 { "−" } else { "+" };
        format!(" {sign} {amount}")
    };
    // `size` alone does not say which number.
    let name = if info.written_as == "size" {
        label
    } else {
        info.written_as.as_str()
    };
    let mut lines = Vec::new();
    match &info.kind {
        // The number in the call is replaced by one per size.
        ArgumentKind::Variable { name: used, .. } if info.shared => {
            lines.push(format!("{name} = {used}{}", difference()));
        }
        ArgumentKind::Literal { value } => lines.push(new(name, *value)),
        ArgumentKind::Missing { default } => {
            lines.push(new(name, default.unwrap_or(value)));
        }
        ArgumentKind::Expression { text } => {
            lines.push(format!("{name} = {text}{}", difference()));
        }
        ArgumentKind::Variable {
            name,
            value,
            uses,
            customizer,
            ..
        } => {
            lines.push(match value {
                Some(value) => new(name, *value),
                None => format!("{name} = its formula{}", difference()),
            });
            match uses.saturating_sub(1) {
                0 => {}
                1 => lines.push(format!("{name} is also used in another place.")),
                others => lines.push(format!("{name} is also used in {others} other places.")),
            }
            if *customizer {
                lines.push(format!("{name} is one of the parameters of the model."));
            }
        }
    }
    if info.shared {
        lines.push("The other sizes given by the same number stay as they are.".into());
    }
    lines
}

/// Refuses a number that is not the one the model was made with: the
/// Customizer can replace the value of a variable, and changing the code would
/// then have no effect.
pub(super) fn check_value(info: &ArgumentInfo, value: f64) -> Result<(), String> {
    let (name, written) = match &info.kind {
        ArgumentKind::Literal { value } => (&info.written_as, Some(*value)),
        ArgumentKind::Variable { name, value, .. } => (name, *value),
        ArgumentKind::Missing { default } => (&info.written_as, *default),
        ArgumentKind::Expression { .. } => return Ok(()),
    };
    let used = value * info.factor;
    match written {
        Some(written) if (written - used).abs() > 1e-6 * used.abs().max(1.0) => Err(format!(
            "{name} is {} in the code, but the model was made with {}: apply the parameters to \
             the file to change it.",
            format_number(written),
            format_number(used)
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
impl PushPull {
    pub fn by(distance: f64) -> Self {
        Self {
            distance,
            ..Self::default()
        }
    }

    /// Adding a new piece also where a size could change.
    pub fn piece(distance: f64, revision: u64) -> Self {
        Self {
            distance,
            as_piece: Some(revision),
            ..Self::default()
        }
    }

    /// The lines of the panel.
    pub fn description(&self, target: &Target<'_>) -> Vec<String> {
        let known = self.face(target).expect("face");
        let face = (*known).as_ref().expect("usable face");
        face.describe(self.distance, self.prefers_piece(target))
    }
}
