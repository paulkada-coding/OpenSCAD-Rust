//! Draws a rectangle, a circle or a polygon on a flat face or on the ground,
//! and makes a piece of it: added to the object, or cut out of it.
//!
//! - `sheet`: the plane, and the points the mouse snaps to;
//! - `shape`: the drawing;
//! - `paint`: how both look over the 3D view.
//!
//! The steps are: choosing the plane, drawing, giving the height. Esc goes
//! back by one.

mod paint;
mod shape;
mod sheet;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use eframe::egui::{self, Color32, DragValue, Key};
use geometry::glam::DVec2;
use scad_syntax::edit::{BooleanOp, attach_to_statement, format_number, insert_at_end};
use viewer::Viewport;

use super::gizmo::{Drag, Handle, HandleKind};
use super::move_tool::dragged;
use super::outline::{OVERLAP, Plane};
use super::{
    Change, Follow, Group, Icon, Look, Mouse, Pointer, Preview, Target, Tool, action, fillet,
    millimeters, number_field,
};
use crate::elements::PickMode;
use shape::{Drawing, Kind, Outline, SMALLEST};
use sheet::{Sheet, Snap, Snapped};

const COLOR: Color32 = Color32::from_rgb(232, 128, 32);
const NO_DRAWING: &str = "Draw a shape first.";
/// More points are not listed in the panel.
const MOST_LISTED: usize = 40;

/// The selected face as a plane, with the revision of the selection.
type Known = (u64, Result<Rc<Sheet>, String>);

#[derive(Default)]
pub struct Sketch {
    /// The plane chosen.
    sheet: Option<Rc<Sheet>>,
    drawing: Drawing,
    /// The finished drawing.
    outline: Option<Outline>,
    /// Out of the plane when positive.
    distance: f64,
    /// The distance when the drag began, until the change is made.
    before: Option<f64>,
    /// Cut through the whole object.
    through: bool,
    /// Why the polygon could not be closed.
    problem: Option<&'static str>,
    look: Option<Look>,
    /// The last plane drawn on, and whether that changed the code: the view
    /// stays as it is for another drawing on the same plane.
    last: Option<Plane>,
    done: Cell<bool>,
    known: RefCell<Option<Known>>,
}

impl Sketch {
    /// `None` when no face is selected.
    fn face(&self, target: &Target<'_>) -> Option<Result<Rc<Sheet>, String>> {
        let picked = target.elements.filter(|p| p.mode == PickMode::Face)?;
        let code = target.code?;
        // Every frame asks several times.
        let known = self.known.borrow().clone();
        if let Some((_, sheet)) = known.filter(|(revision, _)| *revision == picked.revision) {
            return Some(sheet);
        }
        let sheet = Sheet::on_face(&picked, &code).map(Rc::new);
        *self.known.borrow_mut() = Some((picked.revision, sheet.clone()));
        Some(sheet)
    }

    /// Begins to draw on a plane.
    fn enter(&mut self, sheet: Rc<Sheet>) {
        let again = self.last.is_some_and(|last| last.is_same(&sheet.plane));
        if !(self.done.take() && again) {
            self.look = Some(sheet.look());
        }
        self.last = Some(sheet.plane);
        self.drawing.clear();
        self.sheet = Some(sheet);
    }

    /// The drawing is complete: its height is next.
    fn finish(&mut self, outline: Outline) {
        if let Some(sheet) = &self.sheet {
            self.look = Some(sheet.look_aslant(outline.center()));
        }
        self.outline = Some(outline);
        self.distance = 0.0;
        self.before = None;
        self.through = false;
        self.problem = None;
    }

    fn close(&mut self) {
        match self.drawing.closed() {
            Ok(outline) => self.finish(outline),
            Err(problem) => self.problem = Some(problem),
        }
    }

    /// Adds the point at the cursor.
    fn add_point(&mut self) {
        self.problem = None;
        match self.drawing.add() {
            Ok(None) => {}
            Ok(Some(outline)) => self.finish(outline),
            Err(problem) => self.problem = Some(problem),
        }
    }

    /// The plane and the finished drawing.
    fn finished(&self) -> Option<(&Sheet, &Outline)> {
        Some((self.sheet.as_deref()?, self.outline.as_ref()?))
    }

    /// The distance to extrude to, out of the plane when positive.
    fn height(&self, sheet: &Sheet) -> f64 {
        if self.through && sheet.statement.is_some() {
            // Well past the other side.
            -(sheet.depth.ceil() + 1.0)
        } else {
            self.distance
        }
    }

    fn drawing_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (kind, label) in [
                (Kind::Rectangle, "Rectangle"),
                (Kind::Circle, "Circle"),
                (Kind::Polygon, "Polygon"),
            ] {
                if ui
                    .selectable_value(&mut self.drawing.kind, kind, label)
                    .changed()
                {
                    self.drawing.clear();
                    self.problem = None;
                }
            }
        });
        let Some(sheet) = self.sheet.clone() else {
            ui.weak("Click a flat face, or beside the model to draw on the ground.");
            if ui.button("Draw on the ground").clicked() {
                self.enter(Rc::new(Sheet::ground(None, None)));
            }
            return;
        };
        let begun = !self.drawing.points.is_empty();
        ui.weak(match (self.drawing.kind, begun) {
            (Kind::Rectangle, false) => "Click a corner of the rectangle.",
            (Kind::Rectangle, true) => "Click the opposite corner, or type the size.",
            (Kind::Circle, false) => "Click the center of the circle.",
            (Kind::Circle, true) => "Click a point of the circle, or type the diameter.",
            (Kind::Polygon, false) => "Click the first corner of the polygon.",
            (Kind::Polygon, true) => "Click the other corners, then the first one to close it.",
        });
        let entered = self.cursor_fields(ui, &sheet);
        if self.drawing.kind == Kind::Polygon && begun {
            ui.horizontal(|ui| {
                if ui.button("Add point").clicked() {
                    self.add_point();
                }
                let enough = self.drawing.points.len() >= 3;
                if ui.add_enabled(enough, egui::Button::new("Close")).clicked() {
                    self.close();
                }
            });
        }
        if entered {
            self.add_point();
        }
        if let Some(problem) = self.problem {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
        ui.add_space(4.0);
        ui.weak(
            "Grid of 1 mm, 0.1 mm with Ctrl. Points snap to the corners, midpoints and centers of \
             the edges.",
        );
        ui.weak("Right button: pan · Wheel: zoom · Esc: one step back");
        if ui
            .button("Face the plane")
            .on_hover_text("Look at it from the front again")
            .clicked()
        {
            self.look = Some(sheet.look());
        }
    }

    /// The numbers of the point under the mouse, or of the shape it would
    /// give. Returns whether Enter was pressed in one of them.
    fn cursor_fields(&mut self, ui: &mut egui::Ui, sheet: &Sheet) -> bool {
        let first = self.drawing.points.first().copied();
        let cursor = self.drawing.cursor.map_or(sheet.grid, |c| c.at);
        let mut at = cursor;
        let mut entered = false;
        match (self.drawing.kind, first) {
            (Kind::Rectangle, Some(first)) => {
                let mut size = (cursor - first).abs();
                entered |= length_field(ui, "Width", &mut size.x);
                entered |= length_field(ui, "Height", &mut size.y);
                if size != (cursor - first).abs() {
                    at = opposite(first, cursor, size);
                }
            }
            (Kind::Circle, Some(first)) => {
                let shown = match self.drawing.pending() {
                    Some(Outline::Circle { diameter, .. }) => diameter,
                    _ => 0.0,
                };
                let mut diameter = shown;
                entered |= length_field(ui, "Diameter", &mut diameter);
                if diameter != shown {
                    at = first + DVec2::X * diameter / 2.0;
                }
            }
            _ => entered |= position_fields(ui, sheet, &mut at),
        }
        if at != cursor || (entered && self.drawing.cursor.is_none()) {
            self.drawing.cursor = Some(Snapped {
                at,
                pointer: at,
                on: Snap::Typed,
                step: 1.0,
            });
        }
        entered
    }

    /// Returns whether to change the code now.
    fn height_panel(&mut self, ui: &mut egui::Ui) -> bool {
        let (Some(sheet), Some(outline)) = (self.sheet.clone(), self.outline.as_mut()) else {
            return false;
        };
        let mut entered = false;
        shape_fields(ui, &sheet, outline);
        let problem = outline.problem();
        ui.add_space(4.0);

        let on_face = sheet.statement.is_some();
        ui.add_enabled_ui(!self.through, |ui| {
            ui.horizontal(|ui| {
                ui.label(if on_face { "Distance" } else { "Height" });
                entered = number_field(ui, millimeters(DragValue::new(&mut self.distance)));
            });
        });
        if on_face {
            ui.checkbox(&mut self.through, "Cut through all")
                .on_hover_text("Cut to the other side of the object");
        }
        ui.weak("Drag the arrow, or type. Dragging goes by 1 mm; with Ctrl, by 0.1 mm.");
        ui.add_space(4.0);

        let height = self.height(&sheet);
        if let Some(problem) = problem {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        } else if !on_face {
            ui.label("A new object is added at the end of the file.");
        } else if height < 0.0 {
            let deep = format_number(-height);
            ui.label(format!(
                "A piece {deep} mm deep is cut away with a difference()."
            ));
        } else if height > 0.0 {
            let high = format_number(height);
            ui.label(format!("A piece {high} mm high is added with a union()."));
        } else {
            ui.label("Outward adds material; inward cuts it away.");
        }
        ui.add_space(4.0);
        let ready = height != 0.0 && problem.is_none();
        let button = if on_face && height < 0.0 {
            "Cut"
        } else {
            "Extrude"
        };
        let clicked = action(ui, ready, button).clicked();
        ui.weak("Esc: back to the drawing");
        let apply = clicked || (entered && ready);
        if apply {
            // Not the end of a drag.
            self.before = None;
        }
        apply
    }
}

impl Tool for Sketch {
    fn label(&self) -> &'static str {
        "Sketch"
    }

    fn icon(&self) -> Icon {
        Icon::Sketch
    }

    fn group(&self) -> Group {
        Group::Sketch
    }

    fn hint(&self) -> &'static str {
        "Draw on a face or on the ground, then extrude or cut"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::K)
    }

    fn pick_mode(&self) -> PickMode {
        PickMode::Face
    }

    fn most_elements(&self) -> usize {
        1
    }

    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        target.solid()?;
        self.face(target).map_or(Ok(()), |sheet| sheet.map(|_| ()))
    }

    fn reset(&mut self) {
        self.sheet = None;
        self.drawing.clear();
        self.outline = None;
        self.distance = 0.0;
        self.before = None;
        self.through = false;
        self.problem = None;
        self.look = None;
    }

    fn panel(&mut self, ui: &mut egui::Ui, _target: &Target<'_>) -> bool {
        if self.outline.is_some() {
            self.height_panel(ui)
        } else {
            self.drawing_panel(ui);
            false
        }
    }

    fn handles(&self, _target: &Target<'_>) -> Vec<Handle> {
        let Some((sheet, outline)) = self.finished() else {
            return Vec::new();
        };
        if outline.problem().is_some() {
            return Vec::new();
        }
        let axis = sheet.plane.normal();
        vec![Handle {
            kind: HandleKind::Arrow,
            origin: sheet.plane.point(outline.center()) + axis * self.height(sheet),
            axis,
            color: COLOR,
        }]
    }

    fn drag(&mut self, _handle: usize, drag: &Drag, _target: &Target<'_>) {
        if drag.started {
            // From where the arrow is.
            if let Some(sheet) = self.sheet.clone().filter(|_| self.through) {
                self.distance = self.height(&sheet);
                self.through = false;
            }
            self.before = Some(self.distance);
        }
        self.distance = dragged(self.before.unwrap_or(self.distance), drag);
    }

    fn drag_cancelled(&mut self) {
        // A refused number that was typed stays, to be corrected.
        if let Some(before) = self.before.take() {
            self.distance = before;
        }
    }

    fn preview(&self, _target: &Target<'_>) -> Option<Preview> {
        let (sheet, outline) = self.finished()?;
        let height = self.height(sheet);
        (height != 0.0 && outline.problem().is_none())
            .then(|| Preview::Mesh(outline.solid(&sheet.plane, 0.0, height)))
    }

    fn mouse(&self) -> Mouse {
        match (&self.sheet, &self.outline) {
            (None, _) => Mouse::Select,
            (Some(_), None) => Mouse::Draw,
            (Some(_), Some(_)) => Mouse::Look,
        }
    }

    fn pointer(&mut self, pointer: &Pointer<'_>, target: &Target<'_>) {
        let Some(sheet) = self.sheet.clone() else {
            let beside_model = |ray: &geometry::pick::PickRay| {
                let hit = |mesh: &geometry::Mesh| mesh.raycast(ray.origin, ray.direction);
                pointer.model.and_then(hit).is_none()
            };
            match self.face(target) {
                Some(Ok(sheet)) => self.enter(sheet),
                Some(Err(_)) => {}
                None => {
                    if let Some(ray) = pointer.click.filter(beside_model) {
                        self.enter(Rc::new(Sheet::ground(Some(&ray), pointer.model)));
                    }
                }
            }
            return;
        };
        if self.outline.is_some() {
            return;
        }
        // Beside the view, the last point stays: its numbers can be typed.
        if let Some(ray) = pointer.click.or(pointer.hover) {
            let points = &self.drawing.points;
            let start = points
                .first()
                .copied()
                .filter(|_| self.drawing.kind == Kind::Polygon && points.len() >= 3);
            self.drawing.cursor = sheet.snapped(&ray, pointer.fine, start, points);
            if pointer.click.is_some() {
                self.add_point();
            }
        }
    }

    fn paint(&self, painter: &egui::Painter, viewport: &Viewport) {
        if let Some(sheet) = &self.sheet {
            paint::paint(
                painter,
                viewport,
                sheet,
                &self.drawing,
                self.outline.as_ref(),
            );
        }
    }

    fn take_look(&mut self) -> Option<Look> {
        self.look.take()
    }

    fn back(&mut self) -> bool {
        self.problem = None;
        if self.outline.take().is_some() {
            self.distance = 0.0;
            self.through = false;
            self.look = self.sheet.as_ref().map(|sheet| sheet.look());
            return true;
        }
        if self.drawing.points.pop().is_some() {
            return true;
        }
        // A face is left by clearing the selection.
        self.sheet
            .take_if(|sheet| sheet.statement.is_none())
            .is_some()
    }

    fn edit(&self, _target: &Target<'_>, text: &str) -> Result<Change, String> {
        let (sheet, outline) = self.finished().ok_or(NO_DRAWING)?;
        let height = self.height(sheet);
        if height == 0.0 {
            return Ok(Change {
                edits: Vec::new(),
                follow: Follow::Nothing,
                copies: 1,
                done: String::new(),
            });
        }
        if height.abs() < SMALLEST {
            return Err("The height is too small.".into());
        }
        if let Some(problem) = outline.problem() {
            return Err(problem.into());
        }
        let (at, code) = outline
            .code(&fillet::sides_argument(text))
            .ok_or(NO_DRAWING)?;
        let size = format_number(height.abs());
        let plane = &sheet.plane;
        let (edits, follow, done) = match sheet.statement {
            None => {
                let code = plane.extrusion(at, &code, height.min(0.0), height.max(0.0));
                let done = format!("Added an object {size} mm high");
                (insert_at_end(text, &code), Follow::Last, done)
            }
            Some(statement) => {
                let (op, from, to, done) = if height > 0.0 {
                    (BooleanOp::Union, -OVERLAP, height, "Added a piece of")
                } else {
                    (BooleanOp::Difference, height, OVERLAP, "Cut away")
                };
                let code = plane.extrusion(at, &code, from, to);
                (
                    attach_to_statement(text, statement, op, &[&code]),
                    Follow::Statement(statement),
                    format!("{done} {size} mm"),
                )
            }
        };
        let edits = edits.map_err(|err| err.to_string())?;
        self.done.set(true);
        Ok(Change {
            edits,
            follow,
            // The piece is on the plane only, whatever the object repeats.
            copies: 1,
            done,
        })
    }
}

/// The corner opposite to the first one in a rectangle of another size, on the
/// same side of it as `second`.
fn opposite(first: DVec2, second: DVec2, size: DVec2) -> DVec2 {
    let sign = |x: f64| if x < 0.0 { -1.0 } else { 1.0 };
    let toward = second - first;
    first + size * DVec2::new(sign(toward.x), sign(toward.y))
}

/// Returns whether Enter was pressed.
fn length_field(ui: &mut egui::Ui, label: &str, value: &mut f64) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        number_field(ui, millimeters(DragValue::new(value)).range(0.0..=1e6))
    })
    .inner
}

/// A position, measured from the origin of the grid. Returns whether Enter was
/// pressed.
fn position_fields(ui: &mut egui::Ui, sheet: &Sheet, at: &mut DVec2) -> bool {
    let shown = *at - sheet.grid;
    let mut from_grid = shown;
    let entered = ui
        .horizontal(|ui| {
            ui.label("At");
            let x = number_field(ui, millimeters(DragValue::new(&mut from_grid.x)));
            let y = number_field(ui, millimeters(DragValue::new(&mut from_grid.y)));
            x || y
        })
        .inner;
    if from_grid != shown {
        *at = sheet.grid + from_grid;
    }
    entered
}

/// The numbers of a finished drawing.
fn shape_fields(ui: &mut egui::Ui, sheet: &Sheet, outline: &mut Outline) {
    match outline {
        Outline::Rectangle([first, second]) => {
            let old = (*second - *first).abs();
            let mut size = old;
            length_field(ui, "Width", &mut size.x);
            length_field(ui, "Height", &mut size.y);
            if size != old {
                *second = opposite(*first, *second, size);
            }
            // Of the lower corner.
            let low = first.min(*second);
            let mut at = low;
            position_fields(ui, sheet, &mut at);
            *first += at - low;
            *second += at - low;
        }
        Outline::Circle { center, diameter } => {
            length_field(ui, "Diameter", diameter);
            position_fields(ui, sheet, center);
        }
        Outline::Polygon(points) => {
            if points.len() > MOST_LISTED {
                ui.weak(format!("A polygon with {} points", points.len()));
                return;
            }
            for (index, point) in points.iter_mut().enumerate() {
                ui.push_id(index, |ui| position_fields(ui, sheet, point));
            }
        }
    }
}
