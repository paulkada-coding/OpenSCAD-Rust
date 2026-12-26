//! Rounds or bevels the selected edges.
//!
//! - `plan`: what the edges are, the code they belong to and the limits;
//! - `code`: the helper modules and the calls written in the file;
//! - `masks`: the preview.

mod code;
mod masks;
mod plan;

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Color32, DragValue, Key};
use scad_syntax::edit::text_change;

use super::gizmo::{Drag, Handle, HandleKind, snap};
use super::{
    Change, Follow, Group, Icon, Preview, Target, Tool, action, millimeters, number_field,
};
use crate::elements::PickMode;
use plan::{Analysis, Plan, analyze};

pub use code::sides_argument;

/// More edges than anybody clicks.
const MOST_EDGES: usize = 200;
const HANDLE_COLOR: Color32 = Color32::from_rgb(240, 130, 30);
const NOTHING_SELECTED: &str = "Click an edge. Hold Shift to add others.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Fillet,
    Chamfer,
}

pub struct Fillet {
    shape: Shape,
    /// Radius of the fillets, or width of the chamfers on each face.
    size: f64,
    /// Round all the vertical edges of a `linear_extrude` in its 2D shape.
    outline: bool,
    /// The size when the drag began, while there is one.
    before: Option<f64>,
    /// With the revision of the selection it is about.
    analysis: RefCell<Option<(u64, Rc<Analysis>)>>,
}

impl Default for Fillet {
    fn default() -> Self {
        Self {
            shape: Shape::Fillet,
            size: 1.0,
            outline: false,
            before: None,
            analysis: RefCell::new(None),
        }
    }
}

impl Fillet {
    /// What the selected edges allow; `None` when there are none.
    fn analysis(&self, target: &Target<'_>) -> Option<Rc<Analysis>> {
        let (code, picked) = (target.code?, target.elements?);
        let key = picked.revision;
        let mut cached = self.analysis.borrow_mut();
        if let Some((_, analysis)) = cached.as_ref().filter(|(k, _)| *k == key) {
            return Some(analysis.clone());
        }
        let analysis = Rc::new(analyze(&code, &picked));
        *cached = Some((key, analysis.clone()));
        Some(analysis)
    }

    /// Whether the edges are rounded in the 2D shape.
    fn uses_outline(&self, analysis: &Analysis) -> bool {
        self.outline && self.shape == Shape::Fillet && analysis.outline.is_some()
    }

    /// The edges that change.
    fn plan<'a>(&self, analysis: &'a Analysis) -> Result<&'a Plan, String> {
        match &analysis.outline {
            Some(outline) if self.uses_outline(analysis) => Ok(&outline.plan),
            _ => analysis.picked.as_ref().map_err(Clone::clone),
        }
    }

    fn too_large(&self, plan: &Plan) -> bool {
        self.size > plan.largest(self.shape)
    }
}

impl Tool for Fillet {
    fn label(&self) -> &'static str {
        "Fillet"
    }

    fn icon(&self) -> Icon {
        Icon::Fillet
    }

    fn group(&self) -> Group {
        Group::Modify
    }

    fn hint(&self) -> &'static str {
        "Round or bevel the selected edges"
    }

    fn key(&self) -> Option<Key> {
        None
    }

    fn pick_mode(&self) -> PickMode {
        PickMode::Edge
    }

    fn most_elements(&self) -> usize {
        MOST_EDGES
    }

    fn availability(&self, _target: &Target<'_>) -> Result<(), String> {
        // The panel says what to click, and why some edges cannot be changed.
        Ok(())
    }

    fn reset(&mut self) {
        // The size stays, for the next edges; a cancelled drag never happened.
        if let Some(before) = self.before.take() {
            self.size = before;
        }
    }

    fn applied(&mut self) {
        self.before = None;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.shape, Shape::Fillet, "Fillet")
                .on_hover_text("Round");
            ui.selectable_value(&mut self.shape, Shape::Chamfer, "Chamfer")
                .on_hover_text("Bevel");
        });
        let mut entered = false;
        ui.horizontal(|ui| {
            ui.label(match self.shape {
                Shape::Fillet => "Radius",
                Shape::Chamfer => "Width on each face",
            });
            let field = millimeters(DragValue::new(&mut self.size)).range(0.0..=1e6);
            entered = number_field(ui, field);
        });
        let Some(analysis) = self.analysis(target) else {
            ui.weak(NOTHING_SELECTED);
            return false;
        };
        if let Some(outline) = analysis
            .outline
            .as_ref()
            .filter(|_| self.shape == Shape::Fillet)
        {
            ui.checkbox(
                &mut self.outline,
                format!("Round all {} vertical edges", outline.plan.count),
            )
            .on_hover_text(
                "Rounds the 2D shape with offset(), which gives simpler code and follows the \
                 changes of its size",
            );
        }
        let plan = match self.plan(&analysis) {
            Ok(plan) => plan,
            Err(reason) => {
                ui.weak(reason);
                return false;
            }
        };

        let largest = plan.largest(self.shape);
        let too_large = self.too_large(plan);
        let limit = format!("Up to {largest} mm on the faces next to these edges.");
        if too_large {
            ui.colored_label(ui.visuals().warn_fg_color, limit);
        } else {
            ui.weak(limit);
        }
        ui.weak("Dragging goes by 1 mm; with Ctrl, by 0.1 mm.");
        if !self.uses_outline(&analysis) {
            if plan.has_numbers() {
                ui.weak(
                    "The positions are written as numbers: if the sizes of the object change \
                     later, they do not follow.",
                );
            }
            if self.shape == Shape::Fillet && plan.has_plain_corners() {
                ui.weak(
                    "Where edges meet the roundings simply cross. Only the corner of a box with \
                     its three edges selected becomes a part of a sphere.",
                );
            }
        }
        ui.add_space(4.0);
        let text = match (self.shape, plan.count) {
            (Shape::Fillet, 1) => "Round the edge".to_owned(),
            (Shape::Fillet, n) => format!("Round {n} edges"),
            (Shape::Chamfer, 1) => "Bevel the edge".to_owned(),
            (Shape::Chamfer, n) => format!("Bevel {n} edges"),
        };
        let ready = self.size > 0.0 && !too_large;
        let apply = action(ui, ready, &text).clicked() || (entered && ready);
        if apply {
            // Not the end of a drag.
            self.before = None;
        }
        apply
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        let Some(analysis) = self.analysis(target) else {
            return Vec::new();
        };
        let Ok(plan) = self.plan(&analysis) else {
            return Vec::new();
        };
        let (middle, axis) = plan.handle;
        vec![Handle {
            kind: HandleKind::Arrow,
            origin: middle + axis * self.size,
            axis,
            color: HANDLE_COLOR,
        }]
    }

    fn drag(&mut self, _handle: usize, drag: &Drag, target: &Target<'_>) {
        if drag.started {
            self.before = Some(self.size);
            return;
        }
        let Some(analysis) = self.analysis(target) else {
            return;
        };
        let Ok(largest) = self.plan(&analysis).map(|p| p.largest(self.shape)) else {
            return;
        };
        let before = self.before.unwrap_or(self.size);
        let size = snap(before + drag.stepped(1.0, 0.1), 1e-6);
        self.size = size.min(largest).max(0.0);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let analysis = self.analysis(target)?;
        let plan = self.plan(&analysis).ok()?;
        if self.size <= 0.0 || self.too_large(plan) {
            return None;
        }
        Some(Preview::Mesh(masks::preview(plan, self.shape, self.size)))
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let analysis = self.analysis(target).ok_or(NOTHING_SELECTED)?;
        let plan = self.plan(&analysis)?;
        // Released where it was grabbed, or a click on the arrow.
        let unchanged = self.before == Some(self.size);
        if !unchanged && self.too_large(plan) {
            return Err(format!(
                "Too large: up to {} mm fit on the faces next to these edges.",
                plan.largest(self.shape)
            ));
        }
        let new = if unchanged || self.size <= 0.0 {
            text.to_owned()
        } else {
            match &analysis.outline {
                Some(outline) if self.uses_outline(&analysis) => {
                    code::write_offset(text, outline, self.size)
                }
                _ => code::write(text, plan, self.shape, self.size),
            }
            .map_err(|err| err.to_string())?
        };
        let verb = match self.shape {
            Shape::Fillet => "Rounded",
            Shape::Chamfer => "Beveled",
        };
        Ok(Change {
            edits: text_change(text, &new),
            // The edges are gone.
            follow: Follow::Nothing,
            copies: plan.copies(),
            done: match plan.count {
                1 => format!("{verb} an edge"),
                n => format!("{verb} {n} edges"),
            },
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
impl Fillet {
    pub fn with(shape: Shape, size: f64, outline: bool) -> Self {
        Self {
            shape,
            size,
            outline,
            ..Self::default()
        }
    }
}
