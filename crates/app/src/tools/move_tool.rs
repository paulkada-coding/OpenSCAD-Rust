//! Moves the object along the axes.

use eframe::egui::{self, Key};
use geometry::glam::DVec3;
use scad_syntax::edit::Transform;

use super::gizmo::{Drag, Handle, HandleKind, snap};
use super::object::{Axes, Object};
use super::{
    Change, Group, Icon, NO_PLACE, Preview, Target, Tool, action, axes_choice, axis_fields,
    axis_handles, math, millimeters, transformed,
};

#[derive(Default)]
pub struct Move {
    axes: Axes,
    amount: [f64; 3],
    /// The amount when the drag began.
    before: [f64; 3],
}

/// The movement in the model of an amount along each axis.
pub fn along(axes: [DVec3; 3], amount: [f64; 3]) -> DVec3 {
    axes[0] * amount[0] + axes[1] * amount[1] + axes[2] * amount[2]
}

/// The amount after a drag of one of the arrows.
pub fn dragged(before: f64, drag: &Drag) -> f64 {
    // Adding decimals makes noise: 0.1 + 0.2.
    snap(before + drag.stepped(1.0, 0.1), 1e-6)
}

impl Move {
    fn transform(&self, object: &Object) -> Result<Transform, String> {
        let movement = along(object.axes(self.axes), self.amount);
        math::movement_inside(&object.placement(&object.placed), movement)
            .map(Transform::Translate)
            .ok_or_else(|| NO_PLACE.into())
    }
}

impl Tool for Move {
    fn label(&self) -> &'static str {
        "Move"
    }

    fn icon(&self) -> Icon {
        Icon::Move
    }

    fn group(&self) -> Group {
        Group::Transform
    }

    fn hint(&self) -> &'static str {
        "Move the object with the arrows or by typing the distances"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::M)
    }

    fn reset(&mut self) {
        self.amount = [0.0; 3];
    }

    fn panel(&mut self, ui: &mut egui::Ui, _target: &Target<'_>) -> bool {
        axes_choice(ui, &mut self.axes);
        let entered = axis_fields(ui, &mut self.amount, millimeters);
        ui.weak("Dragging goes by 1 mm; with Ctrl, by 0.1 mm.");
        let ready = self.amount != [0.0; 3];
        action(ui, ready, "Move").clicked() || (entered && ready)
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        let Ok(object) = target.object() else {
            return Vec::new();
        };
        let axes = object.axes(self.axes);
        let origin = object.center() + along(axes, self.amount);
        axis_handles(HandleKind::Arrow, origin, axes)
    }

    fn drag(&mut self, handle: usize, drag: &Drag, _target: &Target<'_>) {
        if drag.started {
            self.before = self.amount;
        }
        self.amount[handle] = dragged(self.before[handle], drag);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let object = target.object().ok()?;
        if self.amount == [0.0; 3] {
            return None;
        }
        let transform = self.transform(object).ok()?;
        Some(Preview::Object(object.motions(&object.placed, &transform)))
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        let transform = self.transform(object)?;
        transformed(object, &object.placed, &transform, text, "Moved")
    }
}

#[cfg(test)]
impl Move {
    pub fn by(axes: Axes, amount: [f64; 3]) -> Self {
        Self {
            axes,
            amount,
            before: [0.0; 3],
        }
    }
}
