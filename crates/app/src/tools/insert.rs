//! Adds a cube, a cylinder or a sphere at the end of the file.

use eframe::egui::{self, DragValue};
use scad_syntax::edit::{format_number, insert_at_end};

use super::{Change, Follow, Target, Tool, axis_fields, millimeters, number_field};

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
        }
    }
}

fn vector(v: [f64; 3]) -> String {
    let [x, y, z] = v.map(format_number);
    format!("[{x}, {y}, {z}]")
}

impl Insert {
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

impl Tool for Insert {
    fn label(&self) -> &'static str {
        "Insert"
    }

    fn hint(&self) -> &'static str {
        "Add a cube, a cylinder or a sphere"
    }

    fn ends_when_done(&self) -> bool {
        true
    }

    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        target.solid()
    }

    fn panel(&mut self, ui: &mut egui::Ui, _target: &Target<'_>) -> bool {
        ui.horizontal(|ui| {
            for (kind, label) in [
                (Kind::Cube, "Cube"),
                (Kind::Cylinder, "Cylinder"),
                (Kind::Sphere, "Sphere"),
            ] {
                ui.selectable_value(&mut self.kind, kind, label);
            }
        });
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
        ui.button("Insert").clicked() || entered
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
