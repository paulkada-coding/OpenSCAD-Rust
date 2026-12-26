//! Adds a cube, a cylinder or a sphere at the end of the file: one tool each.

use std::cell::RefCell;
use std::path::Path;

use eframe::egui::{self, DragValue};
use geometry::Mesh;
use mesher::{RenderOptions, Shape};
use scad_eval::{EvalOptions, Evaluator};
use scad_syntax::edit::{format_number, insert_at_end};

use super::{
    Change, Follow, Group, Icon, Preview, Target, Tool, action, axis_fields, millimeters,
    number_field,
};

const SMALLEST: f64 = 0.01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cube,
    Cylinder,
    Sphere,
}

pub struct Insert {
    pub kind: Kind,
    /// Sides of the cube.
    pub size: [f64; 3],
    /// Of the cylinder and of the sphere.
    pub diameter: f64,
    pub height: f64,
    pub position: [f64; 3],
    /// The position is that of the center, not of a corner or of the base. A
    /// sphere always has it.
    pub centered: bool,
    /// More sides than OpenSCAD's default.
    pub smooth: bool,
    /// The last solid shown before inserting it, with its code.
    pub(super) shown: RefCell<Option<(String, Mesh)>>,
}

impl Default for Insert {
    fn default() -> Self {
        Self {
            kind: Kind::Cube,
            size: [20.0; 3],
            diameter: 10.0,
            height: 20.0,
            position: [0.0; 3],
            centered: false,
            smooth: true,
            shown: RefCell::default(),
        }
    }
}

fn vector(v: [f64; 3]) -> String {
    let [x, y, z] = v.map(format_number);
    format!("[{x}, {y}, {z}]")
}

impl Insert {
    pub fn of(kind: Kind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }

    pub fn code(&self) -> String {
        let center = if self.centered { ", center = true" } else { "" };
        let sides = if self.smooth { ", $fn = 64" } else { "" };
        let diameter = format_number(self.diameter);
        let shape = match self.kind {
            Kind::Cube => format!("cube({}{center});", vector(self.size)),
            Kind::Cylinder => format!(
                "cylinder(h = {}, d = {diameter}{center}{sides});",
                format_number(self.height)
            ),
            Kind::Sphere => format!("sphere(d = {diameter}{sides});"),
        };
        if self.position == [0.0; 3] {
            shape
        } else {
            format!("translate({}) {shape}", vector(self.position))
        }
    }
}

/// The solid that a line of code makes.
fn solid_of(code: &str) -> Option<Mesh> {
    let mut evaluator = Evaluator::new(EvalOptions::default());
    let (nodes, error) = evaluator.run(Path::new("preview.scad"), code);
    if error.is_some() {
        return None;
    }
    match mesher::render(&nodes, &RenderOptions::default())
        .ok()?
        .shape
    {
        Shape::Solid(mesh) => Some(mesh),
        _ => None,
    }
}

impl Tool for Insert {
    fn label(&self) -> &'static str {
        match self.kind {
            Kind::Cube => "Box",
            Kind::Cylinder => "Cylinder",
            Kind::Sphere => "Sphere",
        }
    }

    fn icon(&self) -> Icon {
        match self.kind {
            Kind::Cube => Icon::Box,
            Kind::Cylinder => Icon::Cylinder,
            Kind::Sphere => Icon::Sphere,
        }
    }

    fn group(&self) -> Group {
        Group::Solids
    }

    fn hint(&self) -> &'static str {
        match self.kind {
            Kind::Cube => "Add a box",
            Kind::Cylinder => "Add a cylinder",
            Kind::Sphere => "Add a sphere",
        }
    }

    fn ends_when_done(&self) -> bool {
        true
    }

    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        target.solid()
    }

    fn panel(&mut self, ui: &mut egui::Ui, _target: &Target<'_>) -> bool {
        fn length(field: DragValue<'_>) -> DragValue<'_> {
            millimeters(field).range(SMALLEST..=1e6)
        }
        let mut entered = false;
        if self.kind == Kind::Cube {
            ui.label("Size");
            entered |= ui
                .push_id("size", |ui| axis_fields(ui, &mut self.size, length))
                .inner;
        } else {
            ui.horizontal(|ui| {
                ui.label("Diameter");
                entered |= number_field(ui, length(DragValue::new(&mut self.diameter)));
            });
        }
        if self.kind == Kind::Cylinder {
            ui.horizontal(|ui| {
                ui.label("Height");
                entered |= number_field(ui, length(DragValue::new(&mut self.height)));
            });
        }
        ui.label("Position");
        entered |= ui
            .push_id("position", |ui| {
                axis_fields(ui, &mut self.position, millimeters)
            })
            .inner;
        if self.kind != Kind::Sphere {
            ui.checkbox(&mut self.centered, "Centered")
                .on_hover_text("The position is the center, not a corner or the base");
        }
        if self.kind != Kind::Cube {
            ui.checkbox(&mut self.smooth, "Smooth")
                .on_hover_text("64 sides ($fn = 64)");
        }
        let code = egui::RichText::new(self.code()).monospace();
        ui.add(egui::Label::new(code).wrap());
        action(ui, true, "Insert").clicked() || entered
    }

    fn preview(&self, _target: &Target<'_>) -> Option<Preview> {
        let code = self.code();
        let mut shown = self.shown.borrow_mut();
        if shown.as_ref().is_none_or(|(of, _)| *of != code) {
            *shown = solid_of(&code).map(|mesh| (code, mesh));
        }
        shown.as_ref().map(|(_, mesh)| Preview::Mesh(mesh.clone()))
    }

    fn edit(&self, _target: &Target<'_>, text: &str) -> Result<Change, String> {
        let code = self.code();
        Ok(Change {
            edits: insert_at_end(text, &code).map_err(|err| err.to_string())?,
            follow: Follow::Last,
            copies: 1,
            done: format!("Inserted {code}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_is_what_is_inserted() {
        let cylinder = Insert {
            position: [5.0, 0.0, 1.0],
            ..Insert::of(Kind::Cylinder)
        };
        let bounds = solid_of(&cylinder.code()).expect("a solid").bounds();
        assert!((bounds.min - geometry::glam::dvec3(0.0, -5.0, 1.0)).length() < 1e-6);
        assert!((bounds.max - geometry::glam::dvec3(10.0, 5.0, 21.0)).length() < 1e-6);
        assert!(solid_of(&Insert::default().code()).is_some());
        assert!(solid_of(&Insert::of(Kind::Sphere).code()).is_some());
    }
}
