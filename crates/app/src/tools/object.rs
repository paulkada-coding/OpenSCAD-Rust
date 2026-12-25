//! The selected object as the tools see it: its code, the copies it makes and
//! the coordinates each part of its code is written in.

use std::collections::HashMap;
use std::path::Path;

use geometry::csg::SourceRef;
use geometry::glam::{DMat4, DVec3};
use geometry::{Aabb, Mesh};
use scad_syntax::TextRange;
use scad_syntax::edit::{Transform, nested_calls};

use super::math;
use crate::selection::{Provenance, Selection, text_range};

/// A statement of the object: the whole or, when it is made of calls with one
/// object each (`translate(…) rotate(…) cube(1);`), one of those inside.
#[derive(Debug, Clone)]
pub struct Frame {
    /// What a transformation is written around.
    pub statement: TextRange,
    /// For each copy of the object, the placement of the coordinates that
    /// transformation acts in.
    placements: Vec<DMat4>,
}

#[derive(Debug)]
pub struct Object {
    /// The selected statement.
    pub statement: TextRange,
    /// Its first line, for messages.
    pub summary: String,
    /// The statement as it is.
    pub whole: Frame,
    /// The object before the movements at the start of its code: its origin is
    /// the point the object turns around.
    pub placed: Frame,
    /// The object before its rotations and mirrorings too: its axes are the
    /// object's own.
    pub own: Frame,
    /// The triangles of each copy.
    copies: Vec<Mesh>,
    /// The copy that was clicked.
    picked: usize,
    /// It is part of a 2D drawing.
    flat: bool,
    /// The evaluation of the statement that made the clicked copy.
    pub occurrence: u32,
}

/// Which directions the numbers and the handles of a tool follow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Axes {
    #[default]
    World,
    /// Those of the object, turned with it.
    Own,
}

impl Object {
    /// Finds out about the selected code of the file at `path`, whose
    /// evaluated text is `text`. The error says why the tools cannot change
    /// it.
    pub fn new(
        path: &Path,
        text: &str,
        model: &Mesh,
        provenance: &Provenance,
        selection: &Selection,
    ) -> Result<Self, String> {
        let link = selection.current();
        if link.location.path != path {
            let name = link.location.path.file_name();
            return Err(format!(
                "This code is in {}, not in the open file: choose a line of the open file in the \
                 list below.",
                name.map_or_else(|| "another file".into(), |n| n.to_string_lossy())
            ));
        }

        // The evaluations of the statement that made something, and one object
        // of each.
        let mut index_of: HashMap<u32, usize> = HashMap::new();
        let mut samples: Vec<u32> = Vec::new();
        let mut copy_of_instance: Vec<Option<usize>> = Vec::new();
        for instance in provenance.instances() {
            let around = provenance.occurrence_around(instance.occurrence, link.source);
            copy_of_instance.push(around.map(|occurrence| {
                *index_of.entry(occurrence).or_insert_with(|| {
                    samples.push(instance.occurrence);
                    samples.len() - 1
                })
            }));
        }
        let picked = copy_of_instance
            .get(selection.instance as usize)
            .copied()
            .flatten()
            .ok_or("This code did not make any object.")?;
        let occurrence = provenance
            .occurrence_around(samples[picked], link.source)
            .ok_or("This code did not make any object.")?;
        let mut copies: Vec<Vec<[DVec3; 3]>> = vec![Vec::new(); samples.len()];
        for (index, instance) in provenance.triangle_labels().iter().enumerate() {
            let copy = copy_of_instance.get(*instance as usize).copied().flatten();
            if let Some(copy) = copy {
                copies[copy].push(model.triangle(index));
            }
        }

        let statement = text_range(link.source);
        let calls = nested_calls(text, statement).map_err(|err| err.to_string())?;
        // Goes inwards through the calls with these names.
        let inside = |names: &[&str]| -> Option<Frame> {
            let mut found = None;
            for call in &calls {
                // A statement that was not evaluated (`*`) has no placement.
                let Some(placements) = placements_of(provenance, &samples, link.source, call.range)
                else {
                    break;
                };
                found = Some(Frame {
                    statement: call.range,
                    placements,
                });
                if !call.name.as_deref().is_some_and(|n| names.contains(&n)) {
                    break;
                }
            }
            found
        };
        let missing = "This code did not make any object.";
        let object = Self {
            statement,
            summary: link.location.summary(),
            whole: inside(&[]).ok_or(missing)?,
            placed: inside(&["translate", "color"]).ok_or(missing)?,
            own: inside(&["translate", "color", "rotate", "mirror"]).ok_or(missing)?,
            copies: copies.into_iter().map(Mesh::from_triangle_soup).collect(),
            picked,
            flat: provenance.is_flat(),
            occurrence,
        };
        let flat = |frame: &Frame| !frame.placements.iter().all(math::is_invertible);
        if [&object.whole, &object.placed, &object.own]
            .into_iter()
            .any(flat)
        {
            return Err("The object is flattened by the code around it.".into());
        }
        Ok(object)
    }

    /// How many copies of the object the code makes.
    pub fn copy_count(&self) -> usize {
        self.copies.len()
    }

    /// Placement of a frame for the copy that was clicked.
    pub fn placement(&self, frame: &Frame) -> DMat4 {
        frame.placements[self.picked]
    }

    /// Where a frame has its origin in the model, for the clicked copy.
    pub fn origin(&self, frame: &Frame) -> DVec3 {
        self.placement(frame).w_axis.truncate()
    }

    /// Unit vectors of the axes, for the clicked copy.
    pub fn axes(&self, axes: Axes) -> [DVec3; 3] {
        match axes {
            Axes::World => DVec3::AXES,
            Axes::Own => {
                let m = self.placement(&self.own);
                [m.x_axis, m.y_axis, m.z_axis].map(|a| a.truncate().normalize_or_zero())
            }
        }
    }

    /// Box around the visible part of the clicked copy; empty when nothing of
    /// it can be seen.
    pub fn bounds(&self) -> Aabb {
        self.copies[self.picked].bounds()
    }

    /// The center of the object, or its origin when nothing of it can be seen.
    pub fn center(&self) -> DVec3 {
        let bounds = self.bounds();
        if bounds.is_empty() {
            self.origin(&self.own)
        } else {
            bounds.center()
        }
    }

    /// How each copy moves in the model when `transform` is written around the
    /// statement of `frame`.
    pub fn motions(&self, frame: &Frame, transform: &Transform) -> Vec<DMat4> {
        let change = math::matrix_of(transform);
        let motion = |placement: &DMat4| *placement * change * placement.inverse();
        frame.placements.iter().map(motion).collect()
    }

    /// Whether `transform` would take a part of a 2D drawing out of its plane,
    /// where OpenSCAD does not follow it.
    pub fn leaves_plane(&self, frame: &Frame, transform: &Transform) -> bool {
        let stays = |motion: &DMat4| {
            [DVec3::ZERO, DVec3::X, DVec3::Y]
                .iter()
                .all(|p| motion.transform_point3(*p).z.abs() < 1e-6)
        };
        self.flat && !self.motions(frame, transform).iter().all(stays)
    }

    /// The triangles of all the copies after they have moved.
    pub fn moved(&self, motions: &[DMat4]) -> Mesh {
        let mut all = Mesh::new();
        for (copy, motion) in self.copies.iter().zip(motions) {
            let first = all.vertices.len() as u32;
            let vertices = copy.vertices.iter();
            all.vertices
                .extend(vertices.map(|v| motion.transform_point3(*v)));
            // A mirrored triangle would be seen from behind.
            let mirrored = motion.determinant() < 0.0;
            all.triangles.extend(copy.triangles.iter().map(|t| {
                let [a, b, c] = t.map(|v| v + first);
                if mirrored { [a, c, b] } else { [a, b, c] }
            }));
        }
        all
    }

    /// The twelve edges of the box around each copy, after it has moved.
    pub fn moved_boxes(&self, motions: &[DMat4]) -> Vec<[DVec3; 2]> {
        /// With many copies the boxes would hide the model.
        const MOST: usize = 50;
        let mut lines = Vec::new();
        for (copy, motion) in self.copies.iter().zip(motions).take(MOST) {
            let bounds = copy.bounds();
            if bounds.is_empty() {
                continue;
            }
            let corner = |i: usize| {
                let pick = |axis: usize| {
                    if (i >> axis) & 1 == 1 {
                        bounds.max[axis]
                    } else {
                        bounds.min[axis]
                    }
                };
                motion.transform_point3(DVec3::new(pick(0), pick(1), pick(2)))
            };
            for i in 0..8 {
                for axis in 0..3 {
                    if (i >> axis) & 1 == 0 {
                        lines.push([corner(i), corner(i | (1 << axis))]);
                    }
                }
            }
        }
        lines
    }
}

/// The placement of the statement at `range` in each copy of the object made
/// by `object`; `None` when a copy was made without it.
fn placements_of(
    provenance: &Provenance,
    samples: &[u32],
    object: SourceRef,
    range: TextRange,
) -> Option<Vec<DMat4>> {
    let source = SourceRef {
        file: object.file,
        start: range.start().into(),
        end: range.end().into(),
    };
    samples
        .iter()
        .map(|&sample| {
            let occurrence = provenance.occurrence_around(sample, source)?;
            Some(provenance.occurrence(occurrence)?.placement)
        })
        .collect()
}
