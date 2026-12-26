//! Mirrors the object across a plane through its origin.

use eframe::egui;
use geometry::glam::DVec3;
use scad_syntax::edit::Transform;

use super::gizmo::{Drag, Handle, HandleKind};
use super::object::{Axes, Object};
use super::rotate::{frame, unit};
use super::{
    AXIS_NAMES, Change, Group, Icon, Preview, STRETCHED, Target, Tool, action, axes_choice,
    axis_handles, math, transformed,
};

#[derive(Default)]
pub struct Mirror {
    axes: Axes,
    /// The axis across the mirror plane.
    axis: Option<usize>,
}

impl Mirror {
    fn transform(&self, object: &Object, axis: usize) -> Result<Transform, String> {
        let normal = match self.axes {
            Axes::Own => Some(unit(axis)),
            Axes::World => {
                math::normal_inside(&object.placement(&object.placed), DVec3::AXES[axis])
            }
        };
        normal
            .map(Transform::Mirror)
            .ok_or_else(|| STRETCHED.into())
    }
}

impl Tool for Mirror {
    fn label(&self) -> &'static str {
        "Mirror"
    }

    fn icon(&self) -> Icon {
        Icon::Mirror
    }

    fn group(&self) -> Group {
        Group::Transform
    }

    fn hint(&self) -> &'static str {
        "Mirror the object across a plane through its origin"
    }

    fn reset(&mut self) {
        self.axis = None;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        axes_choice(ui, &mut self.axes);
        ui.horizontal(|ui| {
            ui.label("Along:");
            for (axis, name) in AXIS_NAMES.into_iter().enumerate() {
                ui.selectable_value(&mut self.axis, Some(axis), name);
            }
        });
        ui.weak("Or click a handle in the 3D view.");
        if let Some(reason) = target.object().and_then(|o| self.transform(o, 0)).err() {
            ui.weak(reason);
            return false;
        }
        action(ui, self.axis.is_some(), "Mirror").clicked()
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        match target.object() {
            Ok(object) if self.transform(object, 0).is_ok() => axis_handles(
                HandleKind::Box,
                object.origin(frame(object, self.axes)),
                object.axes(self.axes),
            ),
            _ => Vec::new(),
        }
    }

    fn drag(&mut self, handle: usize, _drag: &Drag, _target: &Target<'_>) {
        self.axis = Some(handle);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let object = target.object().ok()?;
        let transform = self.transform(object, self.axis?).ok()?;
        let frame = frame(object, self.axes);
        Some(Preview::Object(object.motions(frame, &transform)))
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        let axis = self.axis.ok_or("Choose the direction first.")?;
        let transform = self.transform(object, axis)?;
        let frame = frame(object, self.axes);
        transformed(object, frame, &transform, text, "Mirrored")
    }
}

#[cfg(test)]
impl Mirror {
    pub fn along(axes: Axes, axis: usize) -> Self {
        Self {
            axes,
            axis: Some(axis),
        }
    }
}
