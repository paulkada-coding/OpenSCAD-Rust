//! Handles in the 3D view: arrows, boxes and rings painted over it at a
//! constant size, which take the mouse before the camera does.

use eframe::egui::{self, Color32, PointerButton, Pos2, Sense, Shape, Stroke, vec2};
use geometry::glam::DVec3;
use viewer::{PickRay, Viewport};

/// Length of the arrows and radius of the rings, in screen points.
const SIZE: f64 = 80.0;
/// How near the pointer must be, in screen points.
const REACH: f32 = 8.0;
/// Arrows seen from this near their direction are not shown (points).
const SHORTEST: f32 = 14.0;
/// Cosine under which a ring is seen from its side and cannot be turned.
const EDGE_ON: f64 = 0.08;
/// Points of a ring.
const RING_POINTS: usize = 64;

/// Colors of the X, Y and Z axes.
pub const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(226, 62, 62),
    Color32::from_rgb(56, 168, 56),
    Color32::from_rgb(64, 112, 240),
];
const ACTIVE: Color32 = Color32::from_rgb(255, 196, 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleKind {
    /// Moves along its axis.
    Arrow,
    /// Like an arrow, ending with a box: for sizes, and to be clicked.
    Box,
    /// Turns around its axis.
    Ring,
    /// Moves freely across its axis.
    Point,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handle {
    pub kind: HandleKind,
    pub origin: DVec3,
    /// Unit vector.
    pub axis: DVec3,
    pub color: Color32,
}

/// How far a handle has been dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    /// The drag has just begun: the amount is still zero.
    pub started: bool,
    /// Millimeters along the axis, or degrees around it (counterclockwise seen
    /// from its tip).
    pub amount: f64,
    /// Where on the axis the handle was grabbed, in millimeters from its
    /// origin.
    pub grip: f64,
    /// How far a [`HandleKind::Point`] has gone.
    pub moved: DVec3,
    /// Ctrl is held down: smaller steps.
    pub fine: bool,
}

impl Drag {
    /// The amount in steps, or in small steps with Ctrl.
    pub fn stepped(&self, step: f64, fine_step: f64) -> f64 {
        snap(self.amount, if self.fine { fine_step } else { step })
    }
}

/// The multiple of `step` nearest to a value.
pub fn snap(value: f64, step: f64) -> f64 {
    // Dividing by a whole number gives `0.3` where `3 * 0.1` does not.
    let per_unit = (1.0 / step).round();
    if step < 1.0 && per_unit > 0.0 {
        (value * per_unit).round() / per_unit
    } else {
        (value / step).round() * step
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GizmoEvent {
    None,
    /// The handle with this index is being dragged.
    Dragged(usize, Drag),
    /// The button was released: what the drag did is final.
    Released,
    /// The handle was clicked without moving it.
    Clicked(usize),
}

struct Grabbed {
    index: usize,
    /// As it was at the beginning: the drag is measured on this one.
    handle: Handle,
    /// Position or angle where it was grabbed.
    from: f64,
    /// Last position or angle.
    last: f64,
    /// Sum of the turns, which can pass 180 degrees.
    turned: f64,
    /// Where a point was grabbed, and how far it is from there.
    start: DVec3,
    moved: DVec3,
}

#[derive(Default)]
pub struct Gizmo {
    hovered: Option<usize>,
    grabbed: Option<Grabbed>,
    /// A drag was cancelled and the button is still down: the camera must not
    /// start moving.
    cancelled: bool,
}

impl Gizmo {
    pub fn is_dragging(&self) -> bool {
        self.grabbed.is_some()
    }

    /// Stops the drag, if any, as if it had never begun.
    pub fn cancel(&mut self) {
        self.cancelled |= self.grabbed.take().is_some();
        self.hovered = None;
    }

    /// Shows the handles over the viewport and follows the mouse on them. To be
    /// called right after the viewport was shown, also with no handles.
    pub fn ui(&mut self, ui: &egui::Ui, viewport: &Viewport, handles: &[Handle]) -> GizmoEvent {
        let rect = viewport.rect();
        let shapes: Vec<Option<Vec<Pos2>>> = handles.iter().map(|h| outline(viewport, h)).collect();

        let (pointer, any_down, fine) = ui.input(|i| {
            (
                i.pointer.hover_pos(),
                i.pointer.any_down(),
                i.modifiers.command,
            )
        });
        self.cancelled &= any_down;
        if self.grabbed.is_none() && !any_down && !ui.input(|i| i.pointer.any_released()) {
            self.hovered = pointer
                .filter(|p| rect.contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id()))
                .and_then(|p| nearest(&shapes, p));
        }

        let mut event = GizmoEvent::None;
        // Over a handle, this area takes the mouse from the viewport.
        if self.grabbed.is_some() || self.hovered.is_some() || self.cancelled {
            let response = ui
                .interact(
                    rect,
                    egui::Id::unique("tool_handles"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            event = self.follow(ui, viewport, handles, &response, fine);
        }

        let painter = ui.painter().with_clip_rect(rect);
        let active = self.grabbed.as_ref().map(|g| g.index).or(self.hovered);
        for (index, (handle, points)) in handles.iter().zip(&shapes).enumerate() {
            let Some(points) = points else {
                continue;
            };
            let color = if active == Some(index) {
                ACTIVE
            } else {
                handle.color
            };
            paint(&painter, handle.kind, points, color);
        }
        event
    }

    fn follow(
        &mut self,
        ui: &egui::Ui,
        viewport: &Viewport,
        handles: &[Handle],
        response: &egui::Response,
        fine: bool,
    ) -> GizmoEvent {
        if self.cancelled {
            return GizmoEvent::None;
        }
        if response.drag_started_by(PointerButton::Primary) {
            let Some((index, handle)) = self.hovered.and_then(|i| Some((i, *handles.get(i)?)))
            else {
                return GizmoEvent::None;
            };
            let ray = ui
                .input(|i| i.pointer.press_origin())
                .map(|pos| viewport.ray_at(pos));
            let from = ray.as_ref().and_then(|ray| position_on(&handle, ray));
            let (Some(ray), Some(from)) = (ray, from) else {
                return GizmoEvent::None;
            };
            self.grabbed = Some(Grabbed {
                index,
                handle,
                from,
                last: from,
                turned: 0.0,
                start: plane_point(&handle, &ray).unwrap_or(handle.origin),
                moved: DVec3::ZERO,
            });
            let drag = Drag {
                started: true,
                amount: 0.0,
                grip: from,
                moved: DVec3::ZERO,
                fine,
            };
            return GizmoEvent::Dragged(index, drag);
        }
        if response.drag_stopped() {
            return if self.grabbed.take().is_some() {
                GizmoEvent::Released
            } else {
                GizmoEvent::None
            };
        }
        if let Some(grabbed) = &mut self.grabbed {
            let ray = response
                .interact_pointer_pos()
                .map(|pos| viewport.ray_at(pos));
            let position = ray
                .as_ref()
                .and_then(|ray| position_on(&grabbed.handle, ray));
            if let Some(at) = ray.and_then(|ray| plane_point(&grabbed.handle, &ray)) {
                grabbed.moved = at - grabbed.start;
            }
            // Where the pointer means nothing, the last position stays.
            let amount = grabbed.advance(position.unwrap_or(grabbed.last));
            let drag = Drag {
                started: false,
                amount,
                grip: grabbed.from,
                moved: grabbed.moved,
                fine,
            };
            return GizmoEvent::Dragged(grabbed.index, drag);
        }
        if response.clicked_by(PointerButton::Primary)
            && let Some(index) = self.hovered.filter(|&i| i < handles.len())
        {
            return GizmoEvent::Clicked(index);
        }
        GizmoEvent::None
    }
}

impl Grabbed {
    /// Moves the handle to a position on it, and tells how far it is from
    /// where it was grabbed.
    fn advance(&mut self, position: f64) -> f64 {
        if self.handle.kind == HandleKind::Ring {
            let step = position - self.last;
            // The shorter way around.
            self.turned += step - 360.0 * (step / 360.0).round();
        }
        self.last = position;
        match self.handle.kind {
            HandleKind::Ring => self.turned,
            HandleKind::Arrow | HandleKind::Box | HandleKind::Point => position - self.from,
        }
    }
}

/// Where a ray meets the plane across the axis of a handle. `None` when the
/// plane is seen from its side.
fn plane_point(handle: &Handle, ray: &PickRay) -> Option<DVec3> {
    let cosine = handle.axis.dot(ray.direction);
    let along = handle.axis.dot(handle.origin - ray.origin) / cosine;
    (cosine.abs() >= EDGE_ON).then(|| ray.origin + ray.direction * along)
}

/// Where a ray meets a handle: millimeters along its axis, or degrees around
/// it, or millimeters from a point. `None` when it is seen from a direction that
/// makes no sense.
fn position_on(handle: &Handle, ray: &PickRay) -> Option<f64> {
    let (axis, direction) = (handle.axis, ray.direction);
    let offset = handle.origin - ray.origin;
    let cosine = axis.dot(direction);
    match handle.kind {
        HandleKind::Arrow | HandleKind::Box => {
            // The point of the axis nearest to the ray.
            let sine_squared = 1.0 - cosine * cosine;
            (sine_squared > 1e-4)
                .then(|| (cosine * direction.dot(offset) - axis.dot(offset)) / sine_squared)
        }
        HandleKind::Point => Some(plane_point(handle, ray)?.distance(handle.origin)),
        HandleKind::Ring => {
            let from_center = plane_point(handle, ray)? - handle.origin;
            let (u, v) = plane_axes(axis);
            Some(from_center.dot(v).atan2(from_center.dot(u)).to_degrees())
        }
    }
}

/// Two directions across an axis, a quarter of a turn apart.
fn plane_axes(axis: DVec3) -> (DVec3, DVec3) {
    let u = axis.any_orthonormal_vector();
    (u, axis.cross(u))
}

/// The points of a handle on the screen; `None` when it cannot be used from
/// this point of view.
fn outline(viewport: &Viewport, handle: &Handle) -> Option<Vec<Pos2>> {
    let center = viewport.project(handle.origin)?;
    let ray = viewport.ray_at(center);
    let along = (handle.origin - ray.origin).dot(ray.direction);
    let size = SIZE * (ray.point_size + ray.point_growth * along);
    match handle.kind {
        HandleKind::Arrow | HandleKind::Box => {
            let tip = viewport.project(handle.origin + handle.axis * size)?;
            (center.distance(tip) >= SHORTEST).then(|| vec![center, tip])
        }
        HandleKind::Point => {
            let faced = handle.axis.dot(ray.direction).abs() >= EDGE_ON;
            faced.then(|| vec![center, center])
        }
        HandleKind::Ring => {
            if handle.axis.dot(ray.direction).abs() < EDGE_ON {
                return None;
            }
            let (u, v) = plane_axes(handle.axis);
            (0..=RING_POINTS)
                .map(|i| {
                    let angle = std::f64::consts::TAU * i as f64 / RING_POINTS as f64;
                    let offset = u * angle.cos() + v * angle.sin();
                    viewport.project(handle.origin + offset * size)
                })
                .collect()
        }
    }
}

/// The handle under the pointer.
fn nearest(shapes: &[Option<Vec<Pos2>>], pointer: Pos2) -> Option<usize> {
    shapes
        .iter()
        .enumerate()
        .filter_map(|(index, points)| {
            let points = points.as_ref()?;
            let distance = points
                .windows(2)
                .map(|ends| distance_to_segment(pointer, ends[0], ends[1]))
                .fold(f32::INFINITY, f32::min);
            (distance <= REACH).then_some((index, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let (along, offset) = (b - a, p - a);
    let length_squared = along.length_sq();
    let t = if length_squared > 0.0 {
        (offset.dot(along) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (offset - along * t).length()
}

fn paint(painter: &egui::Painter, kind: HandleKind, points: &[Pos2], color: Color32) {
    let stroke = Stroke::new(3.0, color);
    let &[from, .., tip] = points else {
        return;
    };
    match kind {
        HandleKind::Ring => {
            painter.add(Shape::line(points.to_vec(), Stroke::new(2.5, color)));
        }
        HandleKind::Arrow => {
            let direction = (tip - from).normalized();
            let side = vec2(-direction.y, direction.x) * 6.0;
            let base = tip - direction * 14.0;
            painter.line_segment([from, base], stroke);
            painter.add(Shape::convex_polygon(
                vec![tip, base + side, base - side],
                color,
                Stroke::NONE,
            ));
        }
        HandleKind::Point => {
            painter.circle(tip, 5.0, color, Stroke::new(1.5, Color32::WHITE));
        }
        HandleKind::Box => {
            painter.line_segment([from, tip], stroke);
            let square = egui::Rect::from_center_size(tip, vec2(12.0, 12.0));
            painter.rect_filled(square, 2.0, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(kind: HandleKind, axis: DVec3) -> Handle {
        Handle {
            kind,
            origin: DVec3::new(1.0, 2.0, 3.0),
            axis,
            color: Color32::RED,
        }
    }

    fn ray(origin: DVec3, target: DVec3) -> PickRay {
        PickRay {
            origin,
            direction: (target - origin).normalize(),
            point_size: 0.0,
            point_growth: 0.001,
        }
    }

    #[test]
    fn steps() {
        assert_eq!(snap(12.4, 1.0), 12.0);
        assert_eq!(snap(-0.6, 1.0), -1.0);
        assert_eq!(snap(0.31, 0.1), 0.3);
        assert_eq!(snap(22.0, 15.0), 15.0);
        let drag = |fine| Drag {
            started: false,
            amount: 7.26,
            grip: 0.0,
            moved: DVec3::ZERO,
            fine,
        };
        assert_eq!(drag(false).stepped(1.0, 0.1), 7.0);
        assert_eq!(drag(true).stepped(1.0, 0.1), 7.3);
    }

    #[test]
    fn positions_on_an_arrow() {
        let arrow = handle(HandleKind::Arrow, DVec3::X);
        for at in [-4.0, 0.0, 12.5] {
            let target = arrow.origin + DVec3::X * at;
            let found = position_on(&arrow, &ray(DVec3::new(30.0, -50.0, 40.0), target));
            assert!((found.expect("position") - at).abs() < 1e-9);
        }
        // Seen from its tip.
        let along = ray(arrow.origin + DVec3::X * 50.0, arrow.origin);
        assert_eq!(position_on(&arrow, &along), None);
    }

    #[test]
    fn points_move_on_their_plane() {
        let point = handle(HandleKind::Point, DVec3::Z);
        let eye = DVec3::new(20.0, -30.0, 60.0);
        let goal = point.origin + DVec3::new(7.0, -2.0, 0.0);
        let found = plane_point(&point, &ray(eye, goal)).expect("position");
        assert!(found.abs_diff_eq(goal, 1e-9));
        assert_eq!(
            plane_point(&point, &ray(point.origin + DVec3::X, goal)),
            None
        );
    }

    #[test]
    fn a_ring_turns_counterclockwise_and_more_than_once() {
        let ring = handle(HandleKind::Ring, DVec3::Z);
        let eye = DVec3::new(20.0, -30.0, 60.0);
        let at = |degrees: f64| {
            let (s, c) = degrees.to_radians().sin_cos();
            let target = ring.origin + DVec3::new(c, s, 0.0) * 5.0;
            position_on(&ring, &ray(eye, target)).expect("position")
        };
        let from = at(10.0);
        let mut grabbed = Grabbed {
            index: 0,
            handle: ring,
            from,
            last: from,
            turned: 0.0,
            start: ring.origin,
            moved: DVec3::ZERO,
        };
        for degrees in (20..=500).step_by(35) {
            let turned = grabbed.advance(at(f64::from(degrees)));
            let expected = f64::from(degrees) - 10.0;
            assert!((turned - expected).abs() < 1e-6, "{turned} {expected}");
        }
        let edge_on = ray(ring.origin + DVec3::X * 50.0, ring.origin);
        assert_eq!(position_on(&ring, &edge_on), None);
    }

    #[test]
    fn the_nearest_handle_is_chosen() {
        let line = |x: f32| Some(vec![Pos2::new(0.0, 0.0), Pos2::new(x, 80.0)]);
        let shapes = [line(0.0), None, line(40.0)];
        assert_eq!(nearest(&shapes, Pos2::new(3.0, 60.0)), Some(0));
        assert_eq!(nearest(&shapes, Pos2::new(29.0, 60.0)), Some(2));
        assert_eq!(nearest(&shapes, Pos2::new(70.0, 10.0)), None);
        assert_eq!(nearest(&shapes, Pos2::new(0.0, 95.0)), None);
    }
}
