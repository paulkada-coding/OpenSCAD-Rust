//! What must be known about the selected edges to round them: which code they
//! belong to, the shape to cut or add in the coordinates of that code, and the
//! largest radius.

use std::cell::OnceCell;

use geometry::csg::SourceRef;
use geometry::glam::{DMat4, DVec3};
use geometry::instance::InstanceShape;
use geometry::topology::{Edge, EdgeKind, FaceKind};
use scad_syntax::TextRange;
use scad_syntax::edit::BooleanOp;

use super::super::{Code, math};
use super::Shape;
use super::code::{self, Names};
use crate::elements::{PickMode, Picked};
use crate::selection::{Provenance, text_range};

/// How far the shapes go past the surfaces they cut, in millimeters of the code:
/// faces that only touch would leave thin walls.
pub const MARGIN: f64 = 0.001;
/// Cosine of the angle (25 degrees) under which two faces or edges continue
/// smoothly into each other.
const SMOOTH: f64 = 0.906;
/// Faces nearer than this to being parallel do not make an edge (radians).
const LEAST_TURN: f64 = 0.02;
/// Sines and cosines smaller than this are rounding.
const TINY: f64 = 1e-6;
/// Relative tolerance on the points of a circle.
const ROUND: f64 = 2e-4;

const CURVED: &str = "One of these edges is on a curved surface. Only straight edges between flat \
                      faces, and round edges between a flat face and a cylinder, can be changed.";
const UNEVEN: &str = "One of these arcs is divided into uneven parts, and cannot be changed.";
const STRETCHED: &str =
    "The object is inside something stretched, where a radius would not stay round.";
const TWO_OBJECTS: &str = "One of these edges is between two separate objects. Combine them first \
                           (Combine → Union).";
const NOT_HERE: &str = "This edge is not made by the code of the open file.";
const NO_CODE: &str = "The code that made this edge is not known.";

/// What the selected edges allow.
pub struct Analysis {
    /// Their fillets, or why they cannot be made.
    pub picked: Result<Plan, String>,
    /// When they are all vertical edges of one `linear_extrude`.
    pub outline: Option<Outline>,
}

/// All the vertical edges of a `linear_extrude`, rounded on its 2D shape.
pub struct Outline {
    pub plan: Plan,
    pub statement: TextRange,
    /// Whether the corners that stick out are rounded.
    pub outer: bool,
    /// Whether the corners that go in are rounded.
    pub inner: bool,
}

pub struct Plan {
    pub parts: Vec<Part>,
    /// How many edges it changes.
    pub count: usize,
    rooms: Vec<Room>,
    /// Size of the model, to draw the preview over its faces.
    size: f64,
    /// Middle of the last edge and the direction its fillet grows in.
    pub handle: (DVec3, DVec3),
}

/// The edges to cut or to fill in the coordinates of one statement.
pub struct Part {
    source: SourceRef,
    pub statement: TextRange,
    /// `Difference` or `Union`.
    pub op: BooleanOp,
    /// Where each copy of the statement is.
    pub placements: Vec<DMat4>,
    /// Millimeters of the model in one of the statement.
    pub scale: f64,
    pub names: Names,
    pub pieces: Vec<Piece>,
    pub corners: Vec<Corner>,
}

/// How far a shape goes beyond an end of its edge.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct End {
    /// In proportion to how far the fillet goes on the faces.
    slope: f64,
    /// A length in the statement.
    reach: f64,
    /// Plus the margin.
    past: bool,
}

impl End {
    const PAST: Self = Self {
        slope: 0.0,
        reach: 0.0,
        past: true,
    };

    /// `far`: how far the fillet goes on the faces.
    pub fn length(self, far: f64) -> f64 {
        self.slope * far + self.reach + if self.past { MARGIN } else { 0.0 }
    }
}

/// An edge, in the coordinates of a statement.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Line {
        ends: [DVec3; 2],
        /// Where the two faces look, counterclockwise around the edge; the
        /// opposite for an inner edge.
        toward: [DVec3; 2],
        over: [End; 2],
    },
    Rim {
        center: DVec3,
        /// A corner of its polygon.
        start: DVec3,
        /// Where the flat face looks; the opposite for an inner edge.
        up: DVec3,
        /// Whether the other face looks toward the center (or, for an inner
        /// edge, away from it).
        hole: bool,
        /// Sides of the whole circle.
        sides: u32,
        /// Counterclockwise from `start`, seen from the tip of `up`.
        angle: f64,
    },
}

/// Where three perpendicular edges meet.
#[derive(Debug, Clone, PartialEq)]
pub struct Corner {
    pub point: DVec3,
    /// Where its faces look, like [`Piece::Line::toward`].
    pub toward: [DVec3; 3],
}

/// Room for the fillet of an edge on one of its faces, or between its ends.
struct Room {
    distance: f64,
    turn: f64,
    /// How much of the room is taken, in proportion to how far the fillet goes
    /// on the faces.
    share: f64,
    /// The turn of the edge on the other side, when it is rounded too.
    other: Option<f64>,
}

/// How far a fillet of radius 1 goes on the faces of an edge.
pub fn spread(shape: Shape, turn: f64) -> f64 {
    match shape {
        Shape::Fillet => (turn / 2.0).tan(),
        Shape::Chamfer => 1.0,
    }
}

/// The angle between the directions two faces look in, counterclockwise
/// around `along`.
pub fn turn_between(along: DVec3, [a, b]: [DVec3; 2]) -> f64 {
    along.cross(a).dot(b).atan2(a.dot(b))
}

impl Plan {
    /// The largest radius that fits, in millimeters of the model.
    pub fn largest(&self, shape: Shape) -> f64 {
        let largest = self
            .rooms
            .iter()
            .map(|room| {
                let other = room.other.map_or(0.0, |turn| spread(shape, turn));
                room.distance / (room.share * spread(shape, room.turn) + other)
            })
            .fold(f64::INFINITY, f64::min);
        // Rounded down, unless it is a round number already.
        (largest * 1000.0 + 1e-3).floor() / 1000.0
    }

    /// How many copies of the objects change.
    pub fn copies(&self) -> usize {
        self.parts
            .iter()
            .map(|p| p.placements.len())
            .max()
            .unwrap_or(1)
    }

    /// Whether some positions are written as numbers.
    pub fn has_numbers(&self) -> bool {
        self.parts.iter().any(|part| {
            part.pieces
                .iter()
                .any(|p| code::has_numbers(p, &part.names))
        })
    }

    /// Whether edges meet where there is no spherical corner.
    pub fn has_plain_corners(&self) -> bool {
        self.parts.iter().any(|part| {
            let ends: Vec<DVec3> = part.line_ends().map(|(_, p)| p).collect();
            ends.iter().enumerate().any(|(i, p)| {
                ends[..i].iter().any(|q| near(*p, *q))
                    && !part.corners.iter().any(|c| near(c.point, *p))
            })
        })
    }

    /// Margin for the preview, which is drawn over the faces of the model.
    pub fn preview_margin(&self) -> f64 {
        self.size * 3e-4
    }
}

impl Part {
    /// The ends of the straight edges, with the index of the edge.
    fn line_ends(&self) -> impl Iterator<Item = (usize, DVec3)> + '_ {
        self.pieces.iter().enumerate().flat_map(|(i, piece)| {
            let ends = match piece {
                Piece::Line { ends, .. } => ends.as_slice(),
                Piece::Rim { .. } => &[],
            };
            ends.iter().map(move |p| (i, *p))
        })
    }

    fn find_corners(&mut self) {
        let ends: Vec<(usize, DVec3)> = self.line_ends().collect();
        let mut corners: Vec<Corner> = Vec::new();
        for (_, point) in &ends {
            if corners.iter().any(|c| near(c.point, *point)) {
                continue;
            }
            let meeting = ends.iter().filter(|(_, p)| near(*p, *point));
            let mut directions: Vec<DVec3> = Vec::new();
            let mut count = 0;
            for (index, _) in meeting {
                count += 1;
                if let Piece::Line { toward, .. } = &self.pieces[*index] {
                    for d in toward {
                        if !directions.iter().any(|e| near(*d, *e)) {
                            directions.push(*d);
                        }
                    }
                }
            }
            let square = |a: DVec3, b: DVec3| a.dot(b).abs() < TINY;
            if let (3, &[a, b, c]) = (count, directions.as_slice())
                && square(a, b)
                && square(b, c)
                && square(c, a)
            {
                corners.push(Corner {
                    point: *point,
                    toward: [a, b, c],
                });
            }
        }
        self.corners = corners;
    }
}

/// The same point or direction, up to what is written in the code.
fn near(a: DVec3, b: DVec3) -> bool {
    a.distance(b) <= 1e-6 + 1e-9 * a.length()
}

pub fn analyze(code: &Code<'_>, picked: &Picked<'_>) -> Analysis {
    let failed = |reason: &str| Analysis {
        picked: Err(reason.to_owned()),
        outline: None,
    };
    if picked.mode != PickMode::Edge {
        return failed("Select edges.");
    }
    let Some(objects) = picked.objects else {
        return failed(NO_CODE);
    };
    let model = Model {
        code,
        picked,
        provenance: code.provenance,
        objects,
        helpers: OnceCell::new(),
    };
    Analysis {
        picked: model.plan(picked.selected),
        outline: model.outline(),
    }
}

/// What is around an edge where it begins, in the model.
struct Wedge {
    faces: [u32; 2],
    /// Out of the object.
    normals: [DVec3; 2],
    /// Along each face, away from the edge.
    inward: [DVec3; 2],
    /// The edge sticks out: rounding it takes material away.
    convex: bool,
}

impl Wedge {
    /// 1 for an outer edge, -1 for an inner one: a fillet that is added is one
    /// that is cut from the empty space.
    fn sign(&self) -> f64 {
        if self.convex { 1.0 } else { -1.0 }
    }

    fn turn(&self) -> f64 {
        let [a, b] = self.normals;
        a.cross(b).length().atan2(a.dot(b))
    }
}

/// The code an edge belongs to.
struct Owner {
    source: SourceRef,
    occurrence: u32,
    /// The only object of the edge, when its shape is written right there.
    shape: Option<InstanceShape>,
}

struct Model<'a> {
    code: &'a Code<'a>,
    picked: &'a Picked<'a>,
    provenance: &'a Provenance,
    objects: &'a [u32],
    /// Where the modules written by this tool are.
    helpers: OnceCell<Vec<TextRange>>,
}

impl Model<'_> {
    fn edges(&self) -> &[Edge] {
        self.picked.topology.edges()
    }

    fn face_kind(&self, face: u32) -> FaceKind {
        self.picked.topology.faces()[face as usize].kind
    }

    /// The object a face belongs to.
    fn object_of(&self, face: u32) -> Option<u32> {
        let face = &self.picked.topology.faces()[face as usize];
        let object = *self.objects.get(*face.triangles.first()? as usize)?;
        ((object as usize) < self.provenance.instances().len()).then_some(object)
    }

    /// Normal of a face along a piece of its border, and the direction that goes
    /// into the face from there.
    fn beside(&self, face: u32, [a, b]: [DVec3; 2]) -> Option<(DVec3, DVec3)> {
        let kind = self.face_kind(face);
        let triangles = &self.picked.topology.faces()[face as usize].triangles;
        triangles.iter().find_map(|&t| {
            let corners = self.picked.mesh.triangle(t as usize);
            // Counterclockwise: the inside is on the left.
            let along = (0..3).find_map(|k| match (corners[k], corners[(k + 1) % 3]) {
                (p, q) if p == a && q == b => Some(b - a),
                (p, q) if p == b && q == a => Some(a - b),
                _ => None,
            })?;
            let normal = match kind {
                FaceKind::Plane { normal, .. } => normal,
                _ => self.picked.mesh.face_normal(t as usize),
            };
            (normal != DVec3::ZERO).then(|| (normal, normal.cross(along).normalize_or_zero()))
        })
    }

    fn wedge(&self, faces: [Option<u32>; 2], segment: [DVec3; 2]) -> Option<Wedge> {
        let faces = [faces[0]?, faces[1]?];
        let (first, first_in) = self.beside(faces[0], segment)?;
        let (second, second_in) = self.beside(faces[1], segment)?;
        Some(Wedge {
            faces,
            normals: [first, second],
            inward: [first_in, second_in],
            convex: first_in.dot(second) < 0.0,
        })
    }

    fn wedge_of(&self, edge: &Edge) -> Option<Wedge> {
        let segment = [*edge.points.first()?, *edge.points.get(1)?];
        self.wedge(edge.faces, segment)
    }

    // ------------------------------------------------------------- the code

    /// Whether a statement is in the open file, and not in a module written by
    /// this tool.
    fn is_editable(&self, source: SourceRef) -> bool {
        let range = text_range(source);
        self.provenance.is_in(source, self.code.path)
            && !self
                .helpers
                .get_or_init(|| code::helper_ranges(self.code.text))
                .iter()
                .any(|h| h.contains_range(range))
    }

    /// The statements around an object, from its own outwards.
    fn chain(&self, object: u32) -> Vec<u32> {
        let mut chain = Vec::new();
        let mut next = Some(self.provenance.instances()[object as usize].occurrence);
        while let Some(index) = next {
            let Some(occurrence) = self.provenance.occurrence(index) else {
                break;
            };
            chain.push(index);
            next = occurrence.parent;
        }
        chain
    }

    /// The innermost statement that makes both faces of an edge.
    fn owner(&self, wedge: &Wedge) -> Result<Owner, String> {
        let object = |i: usize| self.object_of(wedge.faces[i]).ok_or(NO_CODE);
        let (first, second) = (object(0)?, object(1)?);
        let mut candidates = self.chain(first);
        if second != first {
            let others = self.chain(second);
            candidates.retain(|o| others.contains(o));
        }
        if candidates.is_empty() {
            if wedge.convex {
                return Err(TWO_OBJECTS.into());
            }
            // What fills the corner can go with either object: the later one,
            // which was put against the other.
            candidates = self.chain(first.max(second));
            candidates.reverse();
        }
        let mut stretched = false;
        for occurrence in candidates {
            let Some(found) = self.provenance.occurrence(occurrence) else {
                continue;
            };
            if !self.is_editable(found.source) {
                continue;
            }
            if math::scale_of(&found.placement).is_none() {
                stretched = true;
                continue;
            }
            let instance = &self.provenance.instances()[first as usize];
            let own = first == second && instance.occurrence == occurrence && !instance.resized;
            return Ok(Owner {
                source: found.source,
                occurrence,
                shape: own.then_some(instance.shape),
            });
        }
        Err(if stretched { STRETCHED } else { NOT_HERE }.into())
    }

    /// Whether what a statement makes is taken away from the model. Its first
    /// object is never subtracted inside the statement itself.
    fn is_subtracted(&self, owner: &Owner) -> bool {
        self.provenance
            .instances()
            .iter()
            .find(|i| {
                self.provenance
                    .occurrence_around(i.occurrence, owner.source)
                    == Some(owner.occurrence)
            })
            .is_some_and(|i| i.subtracted)
    }

    /// The different places where a statement makes a copy, the given one first.
    /// A loop can also make different objects in the same place: what is written
    /// for one of them is then in the same place for all.
    fn placements(&self, owner: &Owner) -> Vec<DMat4> {
        let mut found = vec![owner.occurrence];
        for instance in self.provenance.instances() {
            let around = self
                .provenance
                .occurrence_around(instance.occurrence, owner.source);
            if let Some(occurrence) = around
                && !found.contains(&occurrence)
            {
                found.push(occurrence);
            }
        }
        let mut places: Vec<DMat4> = Vec::new();
        for occurrence in found {
            if let Some(found) = self.provenance.occurrence(occurrence)
                && !places.iter().any(|p| p.abs_diff_eq(found.placement, 1e-9))
            {
                places.push(found.placement);
            }
        }
        places
    }

    // ------------------------------------------------------------- the plan

    fn plan(&self, selected: &[usize]) -> Result<Plan, String> {
        let mut plan = Plan {
            parts: Vec::new(),
            count: selected.len(),
            rooms: Vec::new(),
            size: self.picked.mesh.bounds().size().length(),
            handle: (DVec3::ZERO, DVec3::Z),
        };
        for &index in selected {
            let edge = &self.edges()[index];
            let wedge = self.wedge_of(edge).ok_or(CURVED)?;
            let turn = wedge.turn();
            if !(LEAST_TURN..=std::f64::consts::PI - LEAST_TURN).contains(&turn) {
                return Err("The faces of one of these edges are almost parallel.".into());
            }
            let owner = self.owner(&wedge)?;
            let part = self.part_for(&mut plan.parts, &owner, wedge.convex);
            let placement = self
                .provenance
                .occurrence(owner.occurrence)
                .map_or(DMat4::IDENTITY, |o| o.placement);
            let place = Place {
                inverse: placement.inverse(),
                scale: part.scale,
            };
            let piece = match edge.kind {
                EdgeKind::Line => self.line(index, &wedge, &place, owner.shape)?,
                EdgeKind::Circle { center, .. } => {
                    self.rim(edge, &wedge, center, &place, owner.shape)?
                }
                EdgeKind::Other => return Err(CURVED.into()),
            };
            if let Piece::Line { ends, over, .. } = &piece {
                // Between walls that lean over it the shape gets shorter, and
                // must not end before it begins.
                let share = -(over[0].slope + over[1].slope);
                if share > TINY {
                    plan.rooms.push(Room {
                        distance: ends[0].distance(ends[1]) * part.scale * 0.95,
                        turn,
                        share,
                        other: None,
                    });
                }
            }
            // The same edge of another copy gives the same code.
            if !part.pieces.iter().any(|p| is_same(p, &piece)) {
                part.pieces.push(piece);
            }
            self.find_room(index, &wedge, selected, &mut plan.rooms);
            let middle = match edge.kind {
                EdgeKind::Line => (edge.points[0] + edge.points[edge.points.len() - 1]) * 0.5,
                _ => edge.points[0],
            };
            plan.handle = (
                middle,
                (wedge.inward[0] + wedge.inward[1]).normalize_or_zero(),
            );
        }
        for part in &mut plan.parts {
            part.find_corners();
        }
        Ok(plan)
    }

    fn part_for<'p>(&self, parts: &'p mut Vec<Part>, owner: &Owner, convex: bool) -> &'p mut Part {
        // Rounding an outer edge of a hole adds to what makes the hole.
        let op = if convex != self.is_subtracted(owner) {
            BooleanOp::Difference
        } else {
            BooleanOp::Union
        };
        let found = parts
            .iter()
            .position(|p| p.source == owner.source && p.op == op);
        let index = found.unwrap_or_else(|| {
            let placements = self.placements(owner);
            let statement = text_range(owner.source);
            parts.push(Part {
                source: owner.source,
                statement,
                op,
                scale: placements.first().and_then(math::scale_of).unwrap_or(1.0),
                placements,
                names: owner.shape.map_or_else(Names::default, |shape| {
                    Names::new(self.code.text, statement, shape)
                }),
                pieces: Vec::new(),
                corners: Vec::new(),
            });
            parts.len() - 1
        });
        &mut parts[index]
    }

    fn line(
        &self,
        index: usize,
        wedge: &Wedge,
        place: &Place,
        shape: Option<InstanceShape>,
    ) -> Result<Piece, String> {
        let is_flat = |f: u32| matches!(self.face_kind(f), FaceKind::Plane { .. });
        if !wedge.faces.into_iter().all(is_flat) {
            return Err(CURVED.into());
        }
        let edge = &self.edges()[index];
        let (first, last) = (edge.points[0], edge.points[edge.points.len() - 1]);
        let along = (last - first).normalize_or_zero();
        let mut over = [
            self.end(index, first, -along, wedge),
            self.end(index, last, along, wedge),
        ]
        .map(|end| End {
            reach: end.reach / place.scale,
            ..end
        });
        let mut ends = [first, last].map(|p| place.point(p));
        // The edge of a cube is rounded from corner to corner, also where
        // something else covers or has already cut it.
        if let Some(InstanceShape::Cube { size, center }) = shape
            && let Some(whole) = cube_edge(ends, size, center)
        {
            ends = whole;
            over = [End::PAST; 2];
        }
        if goes_back(ends[1] - ends[0]) {
            ends.reverse();
            over.reverse();
        }
        let mut toward = wedge.normals.map(|n| place.direction(n * wedge.sign()));
        if turn_between((ends[1] - ends[0]).normalize_or_zero(), toward) < 0.0 {
            toward.reverse();
        }
        Ok(Piece::Line { ends, toward, over })
    }

    /// How the shape for a straight edge ends at `at`, in the model; `out` goes
    /// away from the edge.
    fn end(&self, index: usize, at: DVec3, out: DVec3, wedge: &Wedge) -> End {
        let mut others: Vec<(u32, DVec3)> = Vec::new();
        let mut alike = true;
        for (i, edge) in self.edges().iter().enumerate() {
            let count = edge.points.len();
            if i == index || edge.closed || count < 2 {
                continue;
            }
            let ends = [
                (edge.points[0], edge.points[1]),
                (edge.points[count - 1], edge.points[count - 2]),
            ];
            for (_, next) in ends.into_iter().filter(|(end, _)| *end == at) {
                let Some(other) = self.wedge(edge.faces, [at, next]) else {
                    continue;
                };
                let shares = other.faces.iter().any(|f| wedge.faces.contains(f));
                if shares && (next - at).normalize_or_zero().dot(out) > SMOOTH {
                    // The edge goes on, as an arc or after a small bend.
                    return End::PAST;
                }
                if other.normals[0].dot(other.normals[1]) < SMOOTH {
                    alike &= other.convex == wedge.convex;
                }
                for (face, normal) in other.faces.into_iter().zip(other.normals) {
                    if !wedge.faces.contains(&face) {
                        others.push((face, normal));
                    }
                }
            }
        }

        // How far the shape reaches a flat face, on the line at distance 1 from
        // the edge along `inward`.
        let reaches = |inward: DVec3, normal: DVec3| -inward.dot(normal) / out.dot(normal);
        let is_flat = |f: u32| matches!(self.face_kind(f), FaceKind::Plane { .. });
        if !alike {
            // Against a wall, or flush with the end of an object: must not go
            // into the one or out of the other.
            let slope = others
                .iter()
                .filter(|(face, normal)| is_flat(*face) && out.dot(*normal).abs() > TINY)
                .flat_map(|(_, normal)| wedge.inward.map(|inward| reaches(inward, *normal)))
                .fold(0.0, f64::min);
            return End {
                slope: slope.max(-1.0),
                ..End::default()
            };
        }
        // Out of the object on every side, through the nearest of the faces.
        let sign = wedge.sign();
        let exits: Vec<DVec3> = others
            .iter()
            .filter(|(face, normal)| is_flat(*face) && out.dot(*normal) * sign > TINY)
            .map(|(_, normal)| *normal)
            .collect();
        if exits.is_empty() {
            // As far as the curved surface it meets.
            let reach = others
                .iter()
                .filter(|(face, _)| !is_flat(*face))
                .flat_map(|(face, _)| self.corners(*face))
                .map(|p| (p - at).dot(out))
                .fold(0.0, f64::max);
            return End { reach, ..End::PAST };
        }
        let slope = wedge
            .inward
            .map(|inward| {
                let nearest = exits.iter().map(|normal| reaches(inward, *normal));
                nearest.fold(f64::INFINITY, f64::min)
            })
            .into_iter()
            .fold(0.0, f64::max);
        End { slope, ..End::PAST }
    }

    /// The corners of the triangles of a face.
    fn corners(&self, face: u32) -> impl Iterator<Item = DVec3> + '_ {
        self.picked.topology.faces()[face as usize]
            .triangles
            .iter()
            .flat_map(|&t| self.picked.mesh.triangle(t as usize))
    }

    fn rim(
        &self,
        edge: &Edge,
        wedge: &Wedge,
        center: DVec3,
        place: &Place,
        shape: Option<InstanceShape>,
    ) -> Result<Piece, String> {
        let flat = match wedge.faces.map(|f| self.face_kind(f)) {
            [FaceKind::Plane { .. }, FaceKind::Cylinder { .. }] => 0,
            [FaceKind::Cylinder { .. }, FaceKind::Plane { .. }] => 1,
            _ => return Err(CURVED.into()),
        };
        let up = place.direction(wedge.normals[flat] * wedge.sign());
        let center = place.point(center);
        let points: Vec<DVec3> = edge.points.iter().map(|p| place.point(*p)).collect();
        let outward = place.direction(wedge.normals[1 - flat] * wedge.sign());
        let hole = outward.dot(points[0] - center) < 0.0;
        // A cylinder cut across its axis: an oblique cut is not a circle.
        if up.dot(outward).abs() > 1e-3 {
            return Err(CURVED.into());
        }
        let arc = Arc::new(&points, center, up, edge.closed);

        // Like the edges of a cube, the rim of a cylinder is rounded all around.
        if let Some(InstanceShape::Cylinder {
            h,
            r1,
            r2,
            center: centered,
        }) = shape
            && (r1 - r2).abs() <= TINY
        {
            let (low, high) = if centered {
                (-h / 2.0, h / 2.0)
            } else {
                (0.0, h)
            };
            let z = [low, high]
                .into_iter()
                .find(|z| (center.z - z).abs() <= 1e-5 * (1.0 + h));
            if let Some(z) = z {
                return Ok(Piece::Rim {
                    center: DVec3::new(0.0, 0.0, z),
                    start: DVec3::new(r1, 0.0, z),
                    up: DVec3::new(0.0, 0.0, up.z.signum()),
                    hole,
                    sides: arc.sides().ok_or(UNEVEN)?,
                    angle: 360.0,
                });
            }
        }
        let arc = arc.filter_even().ok_or(UNEVEN)?;
        Ok(Piece::Rim {
            center,
            start: arc.start,
            up,
            hole,
            sides: arc.sides().ok_or(UNEVEN)?,
            angle: arc.angle,
        })
    }

    // ------------------------------------------------------------- the room

    /// Finds what limits the fillet of an edge on its two faces.
    fn find_room(&self, index: usize, wedge: &Wedge, selected: &[usize], rooms: &mut Vec<Room>) {
        let edge = &self.edges()[index];
        let turn = wedge.turn();
        let (first, last) = (edge.points[0], edge.points[edge.points.len() - 1]);
        let length = first.distance(last);
        let along = (last - first).normalize_or_zero();
        for (side, &face) in wedge.faces.iter().enumerate() {
            let inward = wedge.inward[side];
            let circle = match (edge.kind, self.face_kind(face)) {
                (EdgeKind::Circle { center, radius, .. }, FaceKind::Plane { .. }) => {
                    let to_center = inward.dot(center - first) > 0.0;
                    if to_center {
                        rooms.push(Room {
                            distance: radius,
                            turn,
                            share: 1.0,
                            other: None,
                        });
                    }
                    Some((center, radius, to_center))
                }
                _ => None,
            };
            let straight = edge.kind == EdgeKind::Line;
            let mut deepest: f64 = 0.0;
            for (i, other) in self.edges().iter().enumerate() {
                if i == index || !other.faces.contains(&Some(face)) {
                    continue;
                }
                let mut nearest = f64::INFINITY;
                for [a, b] in other.segments() {
                    let depths = [a, b].map(|p| (p - first).dot(inward));
                    deepest = deepest.max(depths[0]).max(depths[1]);
                    let distance = if let Some((center, radius, to_center)) = circle {
                        room_beside_circle([a, b], center, radius, to_center)
                    } else if straight {
                        // The faces next to this one at its ends are cut with it.
                        if [a, b].iter().any(|p| *p == first || *p == last) {
                            continue;
                        }
                        let at = [a, b].map(|p| (p - first).dot(along));
                        room_beside_line(at, depths, length)
                    } else {
                        // On the side of a cylinder, along its axis.
                        let inside = depths.into_iter().filter(|d| *d > TINY * radius_of(edge));
                        inside.reduce(f64::min)
                    };
                    nearest = nearest.min(distance.unwrap_or(f64::INFINITY));
                }
                if nearest.is_finite() {
                    let opposite = selected
                        .contains(&i)
                        .then(|| self.wedge_of(other))
                        .flatten()
                        .map(|w| w.turn());
                    rooms.push(Room {
                        distance: nearest,
                        turn,
                        share: 1.0,
                        other: opposite,
                    });
                }
            }
            if straight && deepest > 0.0 {
                rooms.push(Room {
                    distance: deepest,
                    turn,
                    share: 1.0,
                    other: None,
                });
            }
        }
    }

    // ---------------------------------------------------------- the outline

    /// When all the selected edges are vertical edges of one `linear_extrude`,
    /// what rounding all those like them on the 2D shape does.
    fn outline(&self) -> Option<Outline> {
        let first = self.wedge_of(&self.edges()[*self.picked.selected.first()?])?;
        let object = self.object_of(first.faces[0])?;
        let instance = &self.provenance.instances()[object as usize];
        let InstanceShape::LinearExtrude {
            direction,
            twist,
            scale,
            ..
        } = instance.shape
        else {
            return None;
        };
        let owner = self.owner(&first).ok()?;
        let plain = twist == 0.0 && scale.x == 1.0 && scale.y == 1.0 && direction == DVec3::Z;
        if !plain || owner.shape.is_none() {
            return None;
        }
        let statement = text_range(owner.source);
        if !code::is_call(self.code.text, statement, "linear_extrude") {
            return None;
        }
        let axis = instance
            .placement
            .transform_vector3(DVec3::Z)
            .normalize_or_zero();
        let vertical = |edge: &Edge| -> Option<Wedge> {
            let of_object = |f: Option<u32>| f.is_some_and(|f| self.object_of(f) == Some(object));
            if edge.kind != EdgeKind::Line || !edge.faces.into_iter().all(of_object) {
                return None;
            }
            let along = edge.points[edge.points.len() - 1] - edge.points[0];
            if along.normalize_or_zero().dot(axis).abs() < 1.0 - TINY {
                return None;
            }
            // Where a rounding begins there is no corner.
            self.wedge_of(edge)
                .filter(|w| w.normals[0].dot(w.normals[1]) < SMOOTH)
        };
        let chosen = self
            .picked
            .selected
            .iter()
            .map(|&i| vertical(&self.edges()[i]).map(|w| w.convex))
            .collect::<Option<Vec<bool>>>()?;
        let edges: Vec<usize> = (0..self.edges().len())
            .filter(|&i| vertical(&self.edges()[i]).is_some_and(|w| chosen.contains(&w.convex)))
            .collect();
        let subtracted = self.is_subtracted(&owner);
        let plan = self.plan(&edges).ok()?;
        Some(Outline {
            plan,
            statement,
            outer: chosen.contains(&!subtracted),
            inner: chosen.contains(&subtracted),
        })
    }
}

/// From the model to the coordinates of a statement.
struct Place {
    inverse: DMat4,
    scale: f64,
}

impl Place {
    fn point(&self, p: DVec3) -> DVec3 {
        self.inverse.transform_point3(p)
    }

    /// The placement keeps shapes, so normals turn like any other direction.
    fn direction(&self, d: DVec3) -> DVec3 {
        self.inverse.transform_vector3(d).normalize_or_zero()
    }
}

/// The same edge, whichever end or face comes first.
fn is_same(a: &Piece, b: &Piece) -> bool {
    match (a, b) {
        (Piece::Line { ends, .. }, Piece::Line { ends: others, .. }) => {
            near(ends[0], others[0]) && near(ends[1], others[1])
        }
        (
            Piece::Rim {
                center, start, up, ..
            },
            Piece::Rim {
                center: other_center,
                start: other_start,
                up: other_up,
                ..
            },
        ) => near(*center, *other_center) && near(*start, *other_start) && near(*up, *other_up),
        _ => false,
    }
}

/// Whether an edge is better written from its other end.
fn goes_back(along: DVec3) -> bool {
    let small = TINY * along.length();
    let first = along.to_array().into_iter().find(|x| x.abs() > small);
    first.is_some_and(|x| x < 0.0)
}

/// The whole edge of a cube that a piece of it is on.
fn cube_edge([a, b]: [DVec3; 2], size: DVec3, center: bool) -> Option<[DVec3; 2]> {
    let low = if center { size * -0.5 } else { DVec3::ZERO };
    let high = low + size;
    let slack = 1e-5 * (1.0 + size.max_element());
    let along = (b - a).abs();
    let axis = (0..3).find(|&i| (0..3).all(|j| i == j || along[j] <= slack))?;
    let mut ends = [low, high];
    for i in (0..3).filter(|i| *i != axis) {
        let side = [low[i], high[i]]
            .into_iter()
            .find(|side| (a[i] - side).abs() <= slack)?;
        ends[0][i] = side;
        ends[1][i] = side;
    }
    Some(ends)
}

/// Distance of a segment from a straight edge, along the face, where the edge
/// is. `at`: positions of its ends along the edge, `depths`: across it.
fn room_beside_line(at: [f64; 2], depths: [f64; 2], length: f64) -> Option<f64> {
    let slack = TINY * length;
    if at[0].max(at[1]) <= slack || at[0].min(at[1]) >= length - slack {
        return None;
    }
    let step = at[1] - at[0];
    let depth_at = |x: f64| {
        if step.abs() <= slack {
            depths[0].min(depths[1])
        } else {
            depths[0] + (depths[1] - depths[0]) * (x - at[0]) / step
        }
    };
    let nearest = at.map(|x| depth_at(x.clamp(0.0, length)));
    Some(nearest[0].min(nearest[1])).filter(|d| *d > slack)
}

/// Distance of a segment from a circle in the same plane, on the side toward its
/// center or on the other.
fn room_beside_circle(
    [a, b]: [DVec3; 2],
    center: DVec3,
    radius: f64,
    to_center: bool,
) -> Option<f64> {
    let slack = ROUND * radius;
    if to_center {
        let farthest = [a, b]
            .into_iter()
            .map(|p| radius - p.distance(center))
            .filter(|d| *d > slack);
        return farthest.reduce(f64::min);
    }
    let along = b - a;
    let t = ((center - a).dot(along) / along.length_squared()).clamp(0.0, 1.0);
    let nearest = (a + along * t).distance(center) - radius;
    (nearest > slack).then_some(nearest)
}

fn radius_of(edge: &Edge) -> f64 {
    match edge.kind {
        EdgeKind::Circle { radius, .. } => radius,
        _ => 0.0,
    }
}

/// The corners of a round edge around its axis.
struct Arc {
    start: DVec3,
    /// Degrees, counterclockwise.
    angle: f64,
    /// Angles between the corners, in degrees.
    steps: Vec<f64>,
}

impl Arc {
    fn new(points: &[DVec3], center: DVec3, up: DVec3, closed: bool) -> Self {
        let mut points = points.to_vec();
        let step = |a: DVec3, b: DVec3| {
            let (a, b) = (a - center, b - center);
            up.dot(a.cross(b)).atan2(a.dot(b)).to_degrees()
        };
        if points.len() > 1 && step(points[0], points[1]) < 0.0 {
            points.reverse();
        }
        if closed {
            // From the corner that is written with the simplest numbers.
            let score = |p: &DVec3| {
                let v = *p - center;
                let small = 1e-6 * v.length();
                let zeros = v.to_array().iter().filter(|x| x.abs() <= small).count();
                let positive = v.to_array().iter().all(|x| *x >= -small);
                // On the X axis rather than on another one, like a cylinder.
                (2 * zeros + usize::from(positive), v.x.abs() > small)
            };
            let best = (0..points.len())
                .rev()
                .max_by_key(|&i| score(&points[i]))
                .unwrap_or(0);
            points.rotate_left(best);
            points.extend(points.first().copied());
        }
        let steps: Vec<f64> = points.windows(2).map(|w| step(w[0], w[1])).collect();
        Self {
            start: points.first().copied().unwrap_or(center),
            angle: if closed { 360.0 } else { steps.iter().sum() },
            steps,
        }
    }

    /// The arc, if it is divided into equal parts.
    fn filter_even(self) -> Option<Self> {
        let mean = self.angle / self.steps.len() as f64;
        let even = self.steps.iter().all(|s| (s - mean).abs() <= 1e-3 * mean);
        (even && mean > 0.0).then_some(self)
    }

    /// Sides of the whole circle (`$fn`) that give the arc its corners.
    fn sides(&self) -> Option<u32> {
        let longest = self.steps.iter().copied().fold(0.0, f64::max);
        if longest <= 0.0 {
            return None;
        }
        let whole = 360.0 / longest;
        let nearest = whole.round();
        // An arc of 100 degrees in 3 parts: OpenSCAD rounds their number up.
        let sides = if (whole - nearest).abs() <= 1e-3 * nearest {
            nearest
        } else {
            whole.floor()
        };
        (3.0..=1e5).contains(&sides).then_some(sides as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcs_and_their_sides() {
        let on = |degrees: f64| {
            let (s, c) = degrees.to_radians().sin_cos();
            DVec3::new(1.0 + 5.0 * c, 2.0 + 5.0 * s, 0.0)
        };
        let center = DVec3::new(1.0, 2.0, 0.0);
        let ring: Vec<DVec3> = (0..24).map(|i| on(f64::from(i) * 15.0 + 45.0)).collect();
        for up in [DVec3::Z, -DVec3::Z] {
            let arc = Arc::new(&ring, center, up, true);
            assert_eq!((arc.sides(), arc.angle), (Some(24), 360.0));
            assert!(arc.start.distance(on(0.0)) < 1e-9, "{}", arc.start);
            assert!(arc.filter_even().is_some());
        }
        let quarter: Vec<DVec3> = (0..=4).map(|i| on(f64::from(i) * 22.5)).collect();
        let arc = Arc::new(&quarter, center, -DVec3::Z, false);
        assert!((arc.angle - 90.0).abs() < 1e-9);
        assert!(arc.start.distance(on(90.0)) < 1e-9);
        assert_eq!(arc.sides(), Some(16));
        // 100 degrees in 5 parts.
        let odd: Vec<DVec3> = (0..=5).map(|i| on(f64::from(i) * 20.0)).collect();
        let arc = Arc::new(&odd, center, DVec3::Z, false);
        let sides = f64::from(arc.sides().expect("sides"));
        assert_eq!((sides * arc.angle / 360.0 - 1e-9).ceil(), 5.0);
        let uneven = [on(0.0), on(10.0), on(20.0), on(25.0)];
        let arc = Arc::new(&uneven, center, DVec3::Z, false);
        assert!(arc.filter_even().is_none());
    }

    #[test]
    fn edges_of_a_cube() {
        let v = DVec3::new;
        let size = v(10.0, 20.0, 30.0);
        assert_eq!(
            cube_edge([v(2.0, 20.0, 30.0), v(7.0, 20.0, 30.0)], size, false),
            Some([v(0.0, 20.0, 30.0), v(10.0, 20.0, 30.0)])
        );
        assert_eq!(
            cube_edge([v(5.0, -10.0, 15.0), v(5.0, -10.0, 0.0)], size, true),
            Some([v(5.0, -10.0, -15.0), v(5.0, -10.0, 15.0)])
        );
        assert_eq!(
            cube_edge([v(2.0, 19.0, 30.0), v(7.0, 19.0, 30.0)], size, false),
            None
        );
    }

    #[test]
    fn room_on_a_face() {
        // Opposite edge, hole in the middle, something beside the edge.
        assert_eq!(room_beside_line([-1.0, 11.0], [8.0, 8.0], 10.0), Some(8.0));
        assert_eq!(room_beside_line([4.0, 6.0], [3.0, 5.0], 10.0), Some(3.0));
        assert_eq!(room_beside_line([12.0, 15.0], [1.0, 1.0], 10.0), None);
        let segment = [DVec3::new(8.0, -5.0, 0.0), DVec3::new(8.0, 5.0, 0.0)];
        assert_eq!(
            room_beside_circle(segment, DVec3::ZERO, 5.0, false),
            Some(3.0)
        );
        assert_eq!(room_beside_circle(segment, DVec3::ZERO, 5.0, true), None);
    }
}
