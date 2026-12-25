//! The plane a drawing is on: a flat face of the model, or the ground, with
//! the points the mouse snaps to.

use eframe::egui::Pos2;
use geometry::Mesh;
use geometry::glam::{DVec2, DVec3};
use geometry::pick::PickRay;
use geometry::topology::{EdgeKind, FaceKind};
use scad_syntax::TextRange;
use viewer::Viewport;

use crate::elements::Picked;
use crate::selection::text_range;
use crate::tools::gizmo::snap;
use crate::tools::outline::{self, Plane};
use crate::tools::push_pull::{FaceCode, place_of_piece};
use crate::tools::{Code, Look};

/// How near a corner the pointer must be to snap to it, in screen points; with
/// Ctrl, when positions near a corner may be wanted, less.
const REACH: f64 = 10.0;
const FINE_REACH: f64 = 4.0;
const STEP: f64 = 1.0;
const FINE_STEP: f64 = 0.1;
/// Positions have the decimals of the numbers in the code.
const DECIMALS: f64 = 1e-6;
/// Points this near to each other are the same.
const SAME: f64 = 1e-5;
/// Half of what is seen of the ground when there is no model.
const EMPTY_VIEW: f64 = 50.0;
/// Planes seen from a smaller angle than this (its sine) give no points.
const EDGE_ON: f64 = 0.02;

/// What a point is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Snap {
    Grid,
    Corner,
    Middle,
    Center,
    /// The first point of the polygon, which closes it.
    Start,
    /// A number was typed.
    Typed,
}

/// A point under the mouse.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapped {
    pub at: DVec2,
    /// Where the pointer really is.
    pub pointer: DVec2,
    pub on: Snap,
    pub step: f64,
}

pub struct Sheet {
    pub plane: Plane,
    /// The object the face is on; `None` on the ground.
    pub statement: Option<TextRange>,
    /// How deep the object is under the face.
    pub depth: f64,
    /// Corners, midpoints and centers of the edges of the face.
    pub snaps: Vec<(DVec2, Snap)>,
    /// A point of the grid.
    pub grid: DVec2,
    /// Extent of the face, or of the visible part of the ground.
    pub low: DVec2,
    pub high: DVec2,
}

impl Sheet {
    /// The selected face. The error says why nothing can be drawn on it.
    pub fn on_face(picked: &Picked<'_>, code: &Code<'_>) -> Result<Self, String> {
        let FaceCode {
            index,
            selection,
            instance,
            ..
        } = FaceCode::of(picked, code)?;
        let (mesh, topology) = (picked.mesh, picked.topology);
        let face = &topology.faces()[index];
        let FaceKind::Plane { normal, .. } = face.kind else {
            return Err("Only on flat faces something can be drawn.".into());
        };
        let statement = place_of_piece(instance, &selection, code)?;

        let corners: Vec<DVec3> = face
            .triangles
            .iter()
            .flat_map(|&t| mesh.triangle(t as usize))
            .collect();
        let plane = Plane::new(normal, &corners);
        let flat: Vec<DVec2> = corners.iter().map(|p| plane.flat(*p)).collect();
        let (low, high) = outline::bounds(&flat);

        // The part of the model that this statement makes.
        let source = selection.links[0].source;
        let provenance = code.provenance;
        let is_own: Vec<bool> = provenance
            .instances()
            .iter()
            .map(|i| provenance.occurrence_around(i.occurrence, source).is_some())
            .collect();
        let (on_plane, normal) = (corners[0], plane.normal());
        let depth = provenance
            .triangle_labels()
            .iter()
            .enumerate()
            .filter(|(_, label)| is_own.get(**label as usize).copied().unwrap_or(false))
            .flat_map(|(triangle, _)| mesh.triangle(triangle))
            .map(|p| (on_plane - p).dot(normal))
            .fold(0.0, f64::max);
        let depth = snap(depth, DECIMALS);

        let mut snaps = Vec::new();
        let mut add = |p: DVec3, on: Snap| {
            let at = rounded(plane.flat(p));
            // Two edges end at the same corner.
            let known = |&(p, kind): &(DVec2, Snap)| kind == on && p.distance(at) < SAME;
            if !snaps.iter().any(known) {
                snaps.push((at, on));
            }
        };
        let edges = topology.edges().iter();
        for edge in edges.filter(|e| e.faces.contains(&Some(index as u32))) {
            if let (Some(&first), Some(&last), false) =
                (edge.points.first(), edge.points.last(), edge.closed)
            {
                add(first, Snap::Corner);
                add(last, Snap::Corner);
                if edge.kind == EdgeKind::Line {
                    add((first + last) / 2.0, Snap::Middle);
                }
            }
            if let EdgeKind::Circle { center, .. } = edge.kind {
                add(center, Snap::Center);
            }
        }
        // The middle of a face with four sides, whatever holes it has.
        for line in outline::border(mesh, &face.triangles).unwrap_or_default() {
            let line = line.iter().map(|p| plane.flat(*p)).collect();
            let line = outline::without_useless_points(line);
            if let &[a, b, c, d] = line.as_slice()
                && (a + c).distance(b + d) < SAME
            {
                let center = plane.point((a + c) / 2.0);
                add(center, Snap::Center);
            }
        }

        let first_corner = |a: &&DVec2, b: &&DVec2| {
            let key = |p: DVec2| rounded(p).to_array();
            let ([ax, ay], [bx, by]) = (key(**a), key(**b));
            ay.total_cmp(&by).then(ax.total_cmp(&bx))
        };
        Ok(Self {
            // On sloping faces the numbers of the model mean nothing.
            grid: if plane.is_aligned() {
                DVec2::ZERO
            } else {
                flat.iter().min_by(first_corner).copied().unwrap_or(low)
            },
            plane,
            statement: Some(statement),
            depth,
            snaps,
            low,
            high,
        })
    }

    /// The ground, seen around where a ray meets it.
    pub fn ground(ray: Option<&PickRay>, model: Option<&Mesh>) -> Self {
        let size = model.map(|m| m.bounds().size().length() / 2.0);
        let mut sheet = Self {
            plane: Plane::new(DVec3::Z, &[DVec3::ZERO]),
            statement: None,
            depth: 0.0,
            snaps: vec![(DVec2::ZERO, Snap::Corner)],
            grid: DVec2::ZERO,
            low: DVec2::ZERO,
            high: DVec2::ZERO,
        };
        let size = size.filter(|s| *s > 0.0);
        let radius = size.unwrap_or(EMPTY_VIEW);
        // A new model begins around the origin.
        let center = ray
            .filter(|_| size.is_some())
            .and_then(|ray| sheet.under(ray))
            .map(|(at, _)| at)
            // Near the horizon.
            .filter(|at| at.length() < 20.0 * radius)
            .unwrap_or(DVec2::ZERO);
        sheet.low = center - DVec2::splat(radius);
        sheet.high = center + DVec2::splat(radius);
        sheet
    }

    pub fn center(&self) -> DVec2 {
        (self.low + self.high) / 2.0
    }

    /// The view from in front of the plane.
    pub fn look(&self) -> Look {
        Look {
            from: self.plane.normal(),
            at: self.plane.point(self.center()),
            radius: Some((self.high - self.low).length() / 2.0),
        }
    }

    /// The view that shows how high something on the plane is.
    pub fn look_aslant(&self, at: DVec2) -> Look {
        const FROM: DVec3 = DVec3::new(0.35, -0.75, 0.56);
        let normal = self.plane.normal();
        let signs = [1.0, -1.0];
        let from = signs
            .into_iter()
            .flat_map(|z| signs.map(|y| (y, z)))
            .flat_map(|(y, z)| signs.map(|x| DVec3::new(x, y, z)))
            .map(|sign| FROM * sign)
            .find(|from| (0.3..0.9).contains(&from.dot(normal)));
        Look {
            from: from.unwrap_or_else(|| normal + normal.any_orthonormal_vector()),
            at: self.plane.point(at),
            radius: None,
        }
    }

    /// The point of the plane under a ray, and the size there of a point of the
    /// screen.
    fn under(&self, ray: &PickRay) -> Option<(DVec2, f64)> {
        let normal = self.plane.normal();
        let along = normal.dot(ray.direction);
        if along.abs() < EDGE_ON {
            return None;
        }
        let t = (self.plane.point(DVec2::ZERO) - ray.origin).dot(normal) / along;
        let at = self.plane.flat(ray.origin + ray.direction * t);
        (t > 0.0).then_some((at, ray.point_size + ray.point_growth * t))
    }

    /// The point a click would give. `start` is the first point of a polygon
    /// that can be closed, `others` are points already drawn.
    pub fn snapped(
        &self,
        ray: &PickRay,
        fine: bool,
        start: Option<DVec2>,
        others: &[DVec2],
    ) -> Option<Snapped> {
        let (pointer, point_size) = self.under(ray)?;
        let (step, reach) = if fine {
            (FINE_STEP, FINE_REACH)
        } else {
            (STEP, REACH)
        };
        let nearest = start
            .map(|p| (p, Snap::Start))
            .into_iter()
            .chain(self.snaps.iter().copied())
            .chain(others.iter().map(|p| (*p, Snap::Corner)))
            .map(|(p, on)| (p, on, p.distance(pointer)))
            .filter(|(_, _, distance)| *distance <= reach * point_size)
            // Of those in the same place, the first.
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let (at, on) = nearest.map_or_else(
            || {
                let steps = (pointer - self.grid).to_array().map(|x| snap(x, step));
                (rounded(self.grid + DVec2::from(steps)), Snap::Grid)
            },
            |(p, on, _)| (p, on),
        );
        Some(Snapped {
            at,
            pointer,
            on,
            step,
        })
    }

    /// Where a point of the plane is on the screen.
    pub fn on_screen(&self, viewport: &Viewport, at: DVec2) -> Option<Pos2> {
        viewport.project(self.plane.point(at))
    }
}

fn rounded(p: DVec2) -> DVec2 {
    DVec2::from(p.to_array().map(|x| snap(x, DECIMALS) + 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ray(x: f64, y: f64) -> PickRay {
        PickRay {
            origin: DVec3::new(x, y, 100.0),
            direction: -DVec3::Z,
            point_size: 0.05,
            point_growth: 0.0,
        }
    }

    #[test]
    fn points_snap_to_the_grid_and_to_corners() {
        let mut sheet = Sheet::ground(None, None);
        sheet.snaps = vec![
            (DVec2::new(10.25, 7.5), Snap::Corner),
            (DVec2::new(20.4, 7.5), Snap::Middle),
        ];
        let find = |x: f64, y: f64, fine: bool| {
            let found = sheet.snapped(&ray(x, y), fine, None, &[]).expect("point");
            (found.at, found.on)
        };
        // The reach is half a millimeter, 0.2 with Ctrl.
        assert_eq!(find(3.4, 2.6, false), (DVec2::new(3.0, 3.0), Snap::Grid));
        assert_eq!(find(3.44, 2.68, true), (DVec2::new(3.4, 2.7), Snap::Grid));
        assert_eq!(
            find(10.0, 7.8, false),
            (DVec2::new(10.25, 7.5), Snap::Corner)
        );
        assert_eq!(find(10.0, 7.8, true), (DVec2::new(10.0, 7.8), Snap::Grid));
        assert_eq!(find(20.5, 7.6, true), (DVec2::new(20.4, 7.5), Snap::Middle));
        // The first point of a polygon comes before the corner it is on.
        let start = Some(DVec2::new(10.25, 7.5));
        let found = sheet.snapped(&ray(10.2, 7.5), false, start, &[]);
        assert_eq!(found.expect("point").on, Snap::Start);
        // From below the plane, looking away from it.
        let away = PickRay {
            origin: DVec3::new(0.0, 0.0, -5.0),
            ..ray(0.0, 0.0)
        };
        assert_eq!(sheet.snapped(&away, false, None, &[]), None);
    }

    #[test]
    fn the_height_can_be_seen_from_every_side() {
        for x in [-1.0, -0.4, 0.0, 0.3, 1.0] {
            for y in [-1.0, 0.0, 0.7] {
                for z in [-1.0, 0.0, 0.2, 1.0] {
                    let normal = DVec3::new(x, y, z);
                    if normal == DVec3::ZERO {
                        continue;
                    }
                    let mut sheet = Sheet::ground(None, None);
                    sheet.plane = Plane::new(normal.normalize(), &[DVec3::ZERO]);
                    let from = sheet.look_aslant(DVec2::ZERO).from.normalize();
                    let along = from.dot(normal.normalize());
                    assert!(along > 0.29 && along < 0.91, "{normal}: {along}");
                }
            }
        }
    }
}
