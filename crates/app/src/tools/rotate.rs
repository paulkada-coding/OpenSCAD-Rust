//! Turns the object around its origin.

use eframe::egui::{self, DragValue, Key};
use geometry::glam::DVec3;
use scad_syntax::edit::Transform;

use super::gizmo::{Drag, Handle, HandleKind, snap};
use super::object::{Axes, Frame, Object};
use super::{
    AXIS_NAMES, Change, Group, Icon, Preview, STRETCHED, Target, Tool, action, axes_choice,
    axis_handles, math, number_field, transformed,
};

#[derive(Default)]
pub struct Rotate {
    axes: Axes,
    /// The axis to turn around: 0 to 2.
    axis: usize,
    degrees: f64,
    /// The angle when the drag began.
    before: f64,
}

/// The part of the object's code a rotation or a mirroring is written around.
pub fn frame(object: &Object, axes: Axes) -> &Frame {
    match axes {
        Axes::World => &object.placed,
        Axes::Own => &object.own,
    }
}

/// One of the axes of the object as its code has it.
pub fn unit(axis: usize) -> [f64; 3] {
    DVec3::AXES[axis].to_array()
}

impl Rotate {
    fn transform(&self, object: &Object) -> Result<Transform, String> {
        let angles = match self.axes {
            Axes::Own => Some(unit(self.axis).map(|x| x * self.degrees)),
            Axes::World => {
                let placement = object.placement(&object.placed);
                math::rotation_inside(&placement, DVec3::AXES[self.axis], self.degrees)
            }
        };
        angles
            .map(Transform::Rotate)
            .ok_or_else(|| STRETCHED.into())
    }
}

impl Tool for Rotate {
    fn label(&self) -> &'static str {
        "Rotate"
    }

    fn icon(&self) -> Icon {
        Icon::Rotate
    }

    fn group(&self) -> Group {
        Group::Transform
    }

    fn hint(&self) -> &'static str {
        "Turn the object with the rings or by typing the angle"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::R)
    }

    fn reset(&mut self) {
        self.degrees = 0.0;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        axes_choice(ui, &mut self.axes);
        ui.horizontal(|ui| {
            ui.label("Around:");
            for (axis, name) in AXIS_NAMES.into_iter().enumerate() {
                ui.selectable_value(&mut self.axis, axis, name);
            }
        });
        let field = DragValue::new(&mut self.degrees).speed(1.0).suffix("°");
        let entered = number_field(ui, field);
        ui.weak("Dragging goes by 15°; with Ctrl, by 1°.");
        if let Some(reason) = target.object().and_then(|o| self.transform(o)).err() {
            ui.weak(reason);
            return false;
        }
        let ready = self.degrees != 0.0;
        action(ui, ready, "Rotate").clicked() || (entered && ready)
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        let Ok(object) = target.object() else {
            return Vec::new();
        };
        if self.transform(object).is_err() {
            return Vec::new();
        }
        let frame = frame(object, self.axes);
        let mut axes = object.axes(self.axes);
        // In a mirrored object the angles of the code go the other way.
        if self.axes == Axes::Own && object.placement(frame).determinant() < 0.0 {
            axes = axes.map(|a| -a);
        }
        axis_handles(HandleKind::Ring, object.origin(frame), axes)
    }

    fn drag(&mut self, handle: usize, drag: &Drag, _target: &Target<'_>) {
        if drag.started {
            // Another ring starts from zero: one action turns around one axis.
            self.before = if self.axis == handle {
                self.degrees
            } else {
                0.0
            };
            self.axis = handle;
        }
        self.degrees = snap(self.before + drag.stepped(15.0, 1.0), 1e-6);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let object = target.object().ok()?;
        if self.degrees == 0.0 {
            return None;
        }
        let transform = self.transform(object).ok()?;
        let frame = frame(object, self.axes);
        Some(Preview::Object(object.motions(frame, &transform)))
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        let transform = self.transform(object)?;
        let frame = frame(object, self.axes);
        transformed(object, frame, &transform, text, "Rotated")
    }
}

#[cfg(test)]
impl Rotate {
    pub fn by(axes: Axes, axis: usize, degrees: f64) -> Self {
        Self {
            axes,
            axis,
            degrees,
            before: 0.0,
        }
    }
}
