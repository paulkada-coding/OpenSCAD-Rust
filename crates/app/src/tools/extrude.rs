//! Makes a solid of a 2D drawing: `linear_extrude()` or `rotate_extrude()`
//! around its statements.
//!
//! All of them change: OpenSCAD does not mix 2D and 3D, and would ignore either
//! the new solid or the rest of the drawing.

use std::cell::RefCell;

use eframe::egui::{self, Color32, DragValue, Key};
use geometry::Mesh;
use geometry::csg::SourceRef;
use geometry::glam::{DMat4, DVec3, DVec4};
use geometry::{cos_degrees, sin_degrees};
use scad_syntax::edit::{format_number, wrap_in_calls};

use super::gizmo::{Drag, Handle, HandleKind};
use super::move_tool::dragged;
use super::{
    Change, Code, Follow, Preview, Target, Tool, fillet, millimeters, number_field, outline,
};
use crate::selection::text_range;

const COLOR: Color32 = Color32::from_rgb(232, 128, 32);
/// Sizes cannot be smaller than this (millimeters, or degrees).
const SMALLEST: f64 = 1e-3;
/// Sides of a full turn in the preview.
const SIDES: f64 = 64.0;
const NOT_FLAT: &str = "This is for models that are 2D drawings. To draw on a solid, use Sketch.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Upwards.
    Height,
    /// Around the Z axis: the Y axis of the drawing goes up.
    Turn,
}

pub struct Extrude {
    way: Way,
    /// Downwards when negative.
    height: f64,
    /// Degrees.
    angle: f64,
    /// The height when the drag began.
    before: f64,
    /// The last preview, with its amount: many frames ask for the same one.
    shown: RefCell<Option<(Way, f64, Option<Mesh>)>>,
}

impl Default for Extrude {
    fn default() -> Self {
        Self {
            way: Way::Height,
            height: 0.0,
            angle: 360.0,
            before: 0.0,
            shown: RefCell::new(None),
        }
    }
}

/// The evaluated code of a 2D drawing.
fn drawing<'a>(target: &Target<'a>) -> Result<Code<'a>, String> {
    let code = target.code.filter(|c| c.provenance.is_flat());
    code.ok_or_else(|| NOT_FLAT.into())
}

/// The statements to extrude.
fn statements(code: &Code<'_>) -> Result<Vec<SourceRef>, String> {
    let all: Vec<SourceRef> = code
        .provenance
        .top_statements(code.path)
        .into_iter()
        // `%` shows something that is not part of the model.
        .filter(|s| {
            let statement = &code.text[text_range(*s)];
            !statement
                .chars()
                .take_while(|c| "!#%* ".contains(*c))
                .any(|c| c == '%')
        })
        .collect();
    if all.is_empty() {
        return Err("The drawing is made by another file.".into());
    }
    Ok(all)
}

/// The corners of the box around a drawing.
fn corners(drawing: &Mesh) -> (DVec3, DVec3) {
    let bounds = drawing.bounds();
    (bounds.min, bounds.max)
}

impl Extrude {
    fn amount(&self) -> f64 {
        match self.way {
            Way::Height => self.height,
            Way::Turn => self.angle,
        }
    }

    /// Why the drawing cannot be extruded this way.
    fn problem(&self, drawing: &Mesh) -> Option<&'static str> {
        let (low, high) = corners(drawing);
        (self.way == Way::Turn && low.x < -1e-6 && high.x > 1e-6).then_some(
            "The drawing is on both sides of the Y axis, which it would turn around: move it to \
             one side first.",
        )
    }

    /// The solid that would be made.
    fn solid(&self, drawing: &Mesh) -> Option<Mesh> {
        if self.amount().abs() < SMALLEST || self.problem(drawing).is_some() {
            return None;
        }
        match self.way {
            Way::Height => {
                let top = DMat4::from_translation(DVec3::Z * self.height);
                swept(drawing, &[DMat4::IDENTITY, top], false)
            }
            Way::Turn => {
                let count = (SIDES * self.angle.abs() / 360.0).ceil().max(1.0);
                let places: Vec<DMat4> = (0..=count as u32)
                    .map(|i| {
                        let angle = self.angle * f64::from(i) / count;
                        let out = DVec4::new(cos_degrees(angle), sin_degrees(angle), 0.0, 0.0);
                        DMat4::from_cols(out, DVec4::Z, DVec4::Y, DVec4::W)
                    })
                    .collect();
                swept(drawing, &places, self.angle.abs() >= 360.0)
            }
        }
    }

    /// The calls to write around the statements.
    fn calls(&self, text: &str) -> String {
        match self.way {
            Way::Height => {
                let size = format_number(self.height.abs());
                if self.height < 0.0 {
                    format!("translate([0, 0, -{size}]) linear_extrude({size})")
                } else {
                    format!("linear_extrude({size})")
                }
            }
            Way::Turn => {
                let mut arguments = Vec::new();
                if self.angle.abs() < 360.0 {
                    arguments.push(format!("angle = {}", format_number(self.angle)));
                }
                let sides = fillet::sides_argument(text);
                let sides = sides.trim_start_matches([',', ' ']);
                if !sides.is_empty() {
                    arguments.push(sides.to_owned());
                }
                format!("rotate_extrude({})", arguments.join(", "))
            }
        }
    }
}

/// The solid a flat mesh covers while it goes through some places. `None` when
/// its outline is not closed. With `around`, the last place is the first one.
fn swept(flat: &Mesh, places: &[DMat4], around: bool) -> Option<Mesh> {
    let all: Vec<u32> = (0..flat.triangles.len() as u32).collect();
    let border = outline::border(flat, &all)?;
    let mut soup: Vec<[DVec3; 3]> = Vec::new();
    for pair in places.windows(2) {
        let (from, to) = (&pair[0], &pair[1]);
        for line in &border {
            let next = line.iter().cycle().skip(1);
            for (&a, &b) in line.iter().zip(next) {
                let [a0, b0] = [a, b].map(|p| from.transform_point3(p));
                let [a1, b1] = [a, b].map(|p| to.transform_point3(p));
                soup.push([a0, b0, b1]);
                soup.push([a0, b1, a1]);
            }
        }
    }
    if let (Some(first), Some(last), false) = (places.first(), places.last(), around) {
        for [a, b, c] in flat.triangles() {
            soup.push([a, c, b].map(|p| first.transform_point3(p)));
            soup.push([a, b, c].map(|p| last.transform_point3(p)));
        }
    }
    let mut mesh = Mesh::from_triangle_soup(soup);
    // Downwards, or clockwise.
    if mesh.volume() < 0.0 {
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
    }
    Some(mesh)
}

impl Tool for Extrude {
    fn label(&self) -> &'static str {
        "Extrude"
    }

    fn hint(&self) -> &'static str {
        "Make a solid of a 2D drawing, by raising it or turning it around an axis"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::E)
    }

    fn ends_when_done(&self) -> bool {
        true
    }

    fn availability(&self, target: &Target<'_>) -> Result<(), String> {
        statements(&drawing(target)?).map(|_| ())
    }

    fn reset(&mut self) {
        self.height = 0.0;
        self.angle = 360.0;
        self.shown.take();
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        let Ok(code) = drawing(target) else {
            return false;
        };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.way, Way::Height, "Straight up")
                .on_hover_text("linear_extrude()");
            ui.selectable_value(&mut self.way, Way::Turn, "Around the axis")
                .on_hover_text("rotate_extrude(): the Y axis of the drawing becomes Z");
        });
        let mut entered = false;
        ui.horizontal(|ui| match self.way {
            Way::Height => {
                ui.label("Height:");
                entered = number_field(ui, millimeters(DragValue::new(&mut self.height)));
            }
            Way::Turn => {
                ui.label("Angle:");
                let field = DragValue::new(&mut self.angle).range(-360.0..=360.0);
                entered = number_field(ui, field.suffix("°"));
            }
        });
        if self.way == Way::Height {
            ui.weak("Drag the arrow, or type. Dragging goes by 1 mm; with Ctrl, by 0.1 mm.");
        }
        ui.add_space(4.0);
        let problem = self.problem(code.model);
        let ready = problem.is_none() && self.amount().abs() >= SMALLEST;
        match problem {
            Some(problem) => {
                ui.colored_label(ui.visuals().warn_fg_color, problem);
            }
            None if ready => {
                let calls = egui::RichText::new(self.calls(code.text)).monospace();
                ui.add(egui::Label::new(calls).wrap());
            }
            None => {}
        }
        ui.add_space(4.0);
        let clicked = ui
            .add_enabled(ready, egui::Button::new("Extrude"))
            .clicked();
        clicked || (entered && ready)
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        let code = match drawing(target) {
            Ok(code) if self.way == Way::Height => code,
            _ => return Vec::new(),
        };
        let (low, high) = corners(code.model);
        let center = (low + high) / 2.0;
        vec![Handle {
            kind: HandleKind::Arrow,
            origin: center + DVec3::Z * self.height,
            axis: DVec3::Z,
            color: COLOR,
        }]
    }

    fn drag(&mut self, _handle: usize, drag: &Drag, _target: &Target<'_>) {
        if drag.started {
            self.before = self.height;
        }
        self.height = dragged(self.before, drag);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let code = drawing(target).ok()?;
        let mut shown = self.shown.borrow_mut();
        let amount = self.amount();
        let (_, _, solid) = match shown.take() {
            Some(known) if known.0 == self.way && known.1 == amount => shown.insert(known),
            _ => shown.insert((self.way, amount, self.solid(code.model))),
        };
        solid.clone().map(Preview::Mesh)
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let code = drawing(target)?;
        let amount = self.amount();
        if amount == 0.0 {
            return Ok(Change {
                edits: Vec::new(),
                follow: Follow::Nothing,
                copies: 1,
                done: String::new(),
            });
        }
        if amount.abs() < SMALLEST {
            return Err("The height is too small.".into());
        }
        if let Some(problem) = self.problem(code.model) {
            return Err(problem.into());
        }
        let statements = statements(&code)?;
        let calls = self.calls(text);
        let mut edits = Vec::new();
        for statement in &statements {
            let new = wrap_in_calls(text, text_range(*statement), &calls);
            edits.extend(new.map_err(|err| err.to_string())?);
        }
        // The object that was selected, or the first one.
        let followed = target
            .object()
            .ok()
            .and_then(|object| code.provenance.top_of(code.path, object.statement))
            .filter(|s| statements.contains(s))
            .or_else(|| statements.first().copied())
            .map(text_range);
        let follow = match followed {
            // After a modifier character, the calls are inside the statement.
            Some(range) if edits.iter().any(|e| e.range.start() == range.start()) => {
                Follow::Around(range)
            }
            Some(range) => Follow::Statement(range),
            None => Follow::Nothing,
        };
        Ok(Change {
            edits,
            follow,
            copies: 1,
            done: match self.way {
                Way::Height => format!("Extruded by {} mm", format_number(amount.abs())),
                Way::Turn => format!("Turned by {}°", format_number(amount)),
            },
        })
    }
}

#[cfg(test)]
impl Extrude {
    pub fn up(height: f64) -> Self {
        Self {
            height,
            ..Self::default()
        }
    }

    pub fn around(angle: f64) -> Self {
        Self {
            way: Way::Turn,
            angle,
            ..Self::default()
        }
    }
}
