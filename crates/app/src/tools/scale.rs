//! Scales the object along its own axes, from its origin.

use eframe::egui::{self, DragValue, Key};
use scad_syntax::edit::Transform;

use super::gizmo::{Drag, Handle, HandleKind, snap};
use super::object::Axes;
use super::{
    Change, Group, Icon, Preview, Target, Tool, action, axis_fields, axis_handles, transformed,
};

const SMALLEST: f64 = 0.01;

pub struct Scale {
    factors: [f64; 3],
    /// The same factor on every axis.
    proportional: bool,
    /// The factors when the drag began.
    before: [f64; 3],
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            factors: [1.0; 3],
            proportional: true,
            before: [1.0; 3],
        }
    }
}

fn multiplier(field: DragValue<'_>) -> DragValue<'_> {
    field.speed(0.01).range(SMALLEST..=1000.0).prefix("× ")
}

impl Tool for Scale {
    fn label(&self) -> &'static str {
        "Scale"
    }

    fn icon(&self) -> Icon {
        Icon::Scale
    }

    fn group(&self) -> Group {
        Group::Transform
    }

    fn hint(&self) -> &'static str {
        "Make the object larger or smaller"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::S)
    }

    fn reset(&mut self) {
        self.factors = [1.0; 3];
    }

    fn panel(&mut self, ui: &mut egui::Ui, _target: &Target<'_>) -> bool {
        let old = self.factors;
        if ui
            .checkbox(&mut self.proportional, "Keep proportions")
            .changed()
            && self.proportional
        {
            self.factors = [self.factors[0]; 3];
        }
        let entered = axis_fields(ui, &mut self.factors, multiplier);
        if self.proportional
            && let Some(changed) = (0..3).find(|&i| self.factors[i] != old[i])
        {
            self.factors = [self.factors[changed]; 3];
        }
        ui.weak(
            "From the origin of the object, along its own axes. Dragging goes by 0.1; with Ctrl, \
             by 0.01.",
        );
        let ready = self.factors != [1.0; 3];
        action(ui, ready, "Scale").clicked() || (entered && ready)
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        target.object().map_or_else(
            |_| Vec::new(),
            |object| {
                let origin = object.origin(&object.own);
                axis_handles(HandleKind::Box, origin, object.axes(Axes::Own))
            },
        )
    }

    fn drag(&mut self, handle: usize, drag: &Drag, _target: &Target<'_>) {
        if drag.started {
            self.before = self.factors;
        }
        // Grabbed next to the origin, any movement would be a huge factor.
        let grown = if drag.grip > 1e-9 {
            (drag.grip + drag.amount) / drag.grip
        } else {
            1.0
        };
        let step = if drag.fine { 0.01 } else { 0.1 };
        let factor = |before: f64| {
            // An unmoved handle keeps a typed number.
            if drag.amount == 0.0 {
                before
            } else {
                snap(before * grown, step).max(step)
            }
        };
        if self.proportional {
            self.factors = [factor(self.before[handle]); 3];
        } else {
            self.factors[handle] = factor(self.before[handle]);
        }
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let object = target.object().ok()?;
        (self.factors != [1.0; 3]).then(|| {
            let transform = Transform::Scale(self.factors);
            Preview::Object(object.motions(&object.own, &transform))
        })
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        let transform = Transform::Scale(self.factors);
        transformed(object, &object.own, &transform, text, "Scaled")
    }
}

#[cfg(test)]
impl Scale {
    pub fn by(factors: [f64; 3]) -> Self {
        Self {
            factors,
            proportional: false,
            before: factors,
        }
    }
}
