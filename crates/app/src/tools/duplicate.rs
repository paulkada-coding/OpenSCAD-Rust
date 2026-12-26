//! Makes a copy of the object next to it.

use eframe::egui::{self, Key};
use geometry::glam::DVec3;
use scad_syntax::edit::{Transform, duplicate_statement};

use super::gizmo::{Drag, Handle, HandleKind};
use super::move_tool::{along, dragged};
use super::object::Object;
use super::{
    Change, Follow, Group, Icon, NO_PLACE, OUT_OF_PLANE, Preview, Target, Tool, action,
    axis_fields, axis_handles, math, millimeters,
};

#[derive(Default)]
pub struct Duplicate {
    /// Where the copy is, from the object; beside it when not chosen yet.
    offset: Option<[f64; 3]>,
    /// The offset when the drag began.
    before: [f64; 3],
}

impl Duplicate {
    fn offset(&self, object: &Object) -> [f64; 3] {
        self.offset
            .unwrap_or_else(|| [(object.bounds().size().x + 1.0).ceil(), 0.0, 0.0])
    }

    fn transform(&self, object: &Object) -> Result<Transform, String> {
        let movement = DVec3::from_array(self.offset(object));
        math::movement_inside(&object.placement(&object.whole), movement)
            .map(Transform::Translate)
            .ok_or_else(|| NO_PLACE.into())
    }
}

impl Tool for Duplicate {
    fn label(&self) -> &'static str {
        "Duplicate"
    }

    fn icon(&self) -> Icon {
        Icon::Duplicate
    }

    fn group(&self) -> Group {
        Group::Transform
    }

    fn hint(&self) -> &'static str {
        "Make a copy of the object"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::D)
    }

    fn ends_when_done(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.offset = None;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        let Ok(object) = target.object() else {
            return false;
        };
        ui.label("Position of the copy, from the object:");
        let mut offset = self.offset(object);
        let old = offset;
        let entered = axis_fields(ui, &mut offset, millimeters);
        if offset != old {
            self.offset = Some(offset);
        }
        ui.weak("Dragging an arrow places the copy where it is released.");
        action(ui, true, "Duplicate").clicked() || entered
    }

    fn handles(&self, target: &Target<'_>) -> Vec<Handle> {
        let Ok(object) = target.object() else {
            return Vec::new();
        };
        let origin = object.center() + along(DVec3::AXES, self.offset(object));
        axis_handles(HandleKind::Arrow, origin, DVec3::AXES)
    }

    fn drag(&mut self, handle: usize, drag: &Drag, target: &Target<'_>) {
        let Ok(object) = target.object() else {
            return;
        };
        if drag.started {
            self.before = self.offset(object);
        }
        let mut offset = self.before;
        offset[handle] = dragged(self.before[handle], drag);
        self.offset = Some(offset);
    }

    fn preview(&self, target: &Target<'_>) -> Option<Preview> {
        let object = target.object().ok()?;
        let transform = self.transform(object).ok()?;
        Some(Preview::Object(object.motions(&object.whole, &transform)))
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        let transform = self.transform(object)?;
        if object.leaves_plane(&object.whole, &transform) {
            return Err(OUT_OF_PLANE.into());
        }
        let statement = object.whole.statement;
        let edits = duplicate_statement(text, statement, Some(&transform))
            .map_err(|err| err.to_string())?;
        Ok(Change {
            edits,
            follow: Follow::Next(statement),
            copies: object.copy_count(),
            done: format!("Copied {}", object.summary),
        })
    }
}

#[cfg(test)]
impl Duplicate {
    pub fn at(offset: [f64; 3]) -> Self {
        Self {
            offset: Some(offset),
            before: offset,
        }
    }
}
