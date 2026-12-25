//! From a face and a distance to the new code, evaluated again: the face must
//! be exactly where it was dragged, and the opposite one where it was.

use std::path::Path;

use geometry::Mesh;
use geometry::glam::{DMat4, DVec3};
use geometry::instance::{Instance, InstanceShape};
use geometry::topology::Topology;
use mesher::{RenderOptions, Shape};
use scad_eval::{EvalOptions, Evaluator};
use scad_syntax::TextRange;
use scad_syntax::edit::apply_edits;

use super::gizmo::Drag;
use super::push_pull::PushPull;
use super::tests::{PARENTS, STRETCHING};
use super::{Change, Code, Follow, Object, Preview, Target, Tool};
use crate::elements::{PickMode, Picked};
use crate::selection::Provenance;

const FILE: &str = "model.scad";
const NEAR: f64 = 1e-4;
const REVISION: u64 = 7;

pub(super) struct Model {
    pub text: String,
    pub mesh: Mesh,
    pub provenance: Provenance,
    pub topology: Topology,
}

pub(super) fn model(text: &str) -> Model {
    let mut evaluator = Evaluator::new(EvalOptions::default());
    let (nodes, error) = evaluator.run(Path::new(FILE), text);
    assert!(error.is_none(), "{text}");
    let mut output = mesher::render(&nodes, &RenderOptions::default()).expect("render");
    let provenance = Provenance::take(&mut output, &evaluator).expect("provenance");
    let Shape::Solid(mesh) = output.shape else {
        panic!("not a solid: {text}");
    };
    let topology = Topology::new(&mesh, Some(provenance.triangle_labels()));
    Model {
        text: text.to_owned(),
        mesh,
        provenance,
        topology,
    }
}

impl Model {
    /// First point of the surface seen from `from`, with its triangle.
    pub fn seen(&self, from: DVec3, direction: DVec3) -> Option<(DVec3, usize)> {
        let hit = self.mesh.raycast(from, direction)?;
        Some((from + direction * hit.t, hit.triangle))
    }

    /// The face at a point, seen from outside.
    #[track_caller]
    pub fn face(&self, point: DVec3, normal: DVec3) -> usize {
        let seen = self.seen(point + normal * 0.01, -normal);
        let (at, triangle) = seen.expect("a face");
        assert!(at.distance(point) < 1e-3, "{}: {at} {point}", self.text);
        self.topology.face_of(triangle).expect("face")
    }

    fn with_target<T>(&self, selected: &[usize], run: impl FnOnce(&Target<'_>) -> T) -> T {
        self.with_elements(PickMode::Face, selected, run)
    }

    pub fn with_elements<T>(
        &self,
        mode: PickMode,
        selected: &[usize],
        run: impl FnOnce(&Target<'_>) -> T,
    ) -> T {
        let object: Result<Object, String> = Err(String::new());
        let picked = Picked {
            mode,
            mesh: &self.mesh,
            objects: Some(self.provenance.triangle_labels()),
            topology: &self.topology,
            selected,
            revision: REVISION,
        };
        run(&Target {
            object: &object,
            second: &object,
            elements: Some(picked),
            code: Some(Code {
                path: Path::new(FILE),
                text: &self.text,
                model: &self.mesh,
                provenance: &self.provenance,
            }),
        })
    }
}

struct Outcome {
    change: Change,
    after: Model,
    followed: TextRange,
    /// The lines of the panel.
    said: Vec<String>,
}

/// Uses the tool on the face at a point, and checks that the face is where it
/// was asked to be, also in the preview.
#[track_caller]
fn check(before: &Model, point: DVec3, normal: DVec3, distance: f64, tool: &PushPull) -> Outcome {
    let face = before.face(point, normal);
    let (change, preview, said) = before.with_target(&[face], |target| {
        assert_eq!(tool.availability(target), Ok(()), "{}", before.text);
        (
            tool.edit(target, &before.text).expect("edit"),
            tool.preview(target),
            tool.description(target),
        )
    });
    let text = apply_edits(&before.text, &change.edits).expect("apply");
    let after = model(&text);
    let what = format!("{distance} on {:?}: {text:?}", before.text);

    let goal = point + normal * distance;
    let seen = after.seen(goal + normal * 0.005, -normal);
    let (at, triangle) = seen.unwrap_or_else(|| panic!("nothing there: {what}"));
    assert!(at.distance(goal) < NEAR, "{at} instead of {goal}: {what}");
    let turned = after.mesh.face_normal(triangle).dot(normal);
    assert!(turned > 0.99, "another face: {what}");

    let Some(Preview::Mesh(preview)) = preview else {
        panic!("no preview: {what}");
    };
    let on_goal = |p: &DVec3| (*p - goal).dot(normal).abs() < NEAR;
    assert!(preview.vertices.iter().any(on_goal), "preview: {what}");

    let followed = change.follow.find(&text, &change.edits).expect("followed");
    // The face is on the object that is selected.
    let selected = after
        .provenance
        .select_statement(Path::new(FILE), followed)
        .unwrap_or_else(|| panic!("nothing selected: {what}"));
    if change.copies == 1 {
        let label = after.provenance.triangle_labels()[triangle];
        assert_eq!(label, selected.instance, "{what}");
    }
    Outcome {
        change,
        after,
        followed,
        said,
    }
}

/// [`check`], for a change of size: the opposite side must not move.
#[track_caller]
fn check_size(before: &Model, point: DVec3, normal: DVec3, distance: f64) -> Outcome {
    let outcome = check(before, point, normal, distance, &PushPull::by(distance));
    let what = format!("{distance} on {:?}: {:?}", before.text, outcome.after.text);
    assert!(
        matches!(outcome.change.follow, Follow::Statement(_)),
        "a new piece: {what}"
    );
    let opposite = |model: &Model, from: DVec3, direction: DVec3| {
        let seen = model.seen(from + direction * 0.005, direction);
        seen.map(|(at, _)| at.dot(normal))
    };
    let goal = point + normal * distance;
    // Through the material, and through the hole in front of the face.
    for direction in [-normal, normal] {
        let old = opposite(before, point, direction);
        let new = opposite(&outcome.after, goal, direction);
        match (old, new) {
            (None, None) => {}
            (Some(old), Some(new)) => {
                assert!((old - new).abs() < NEAR, "{old} is now {new}: {what}");
            }
            _ => panic!("{old:?} is now {new:?}: {what}"),
        }
    }
    outcome
}

/// A point and the normal of the sides that have a size, in the coordinates
/// of the shape.
pub(super) fn sides(shape: &InstanceShape) -> Vec<(DVec3, DVec3)> {
    let ends = |low: DVec3, high: DVec3| vec![(low, -DVec3::Z), (high, DVec3::Z)];
    match *shape {
        InstanceShape::Cube { size, center } => {
            let middle = if center { DVec3::ZERO } else { size / 2.0 };
            DVec3::AXES
                .into_iter()
                .flat_map(|axis| {
                    let to_side = axis * size / 2.0;
                    // Away from the diagonals: a ray along the line between two
                    // triangles can miss both.
                    let across = (DVec3::ONE - axis) * DVec3::new(0.7, 1.1, 0.4);
                    let at = middle + across;
                    [(at - to_side, -axis), (at + to_side, axis)]
                })
                .collect()
        }
        InstanceShape::Cylinder { h, center, .. } => {
            let low = if center { -h / 2.0 } else { 0.0 };
            // Not in the center, where many triangles may meet.
            let point = |z: f64| DVec3::new(0.7, 0.4, z);
            ends(point(low), point(low + h))
        }
        InstanceShape::LinearExtrude {
            height,
            direction,
            center,
            ..
        } => {
            let whole = direction * height;
            let low = if center { -whole / 2.0 } else { DVec3::ZERO };
            let inside = DVec3::new(3.1, 4.2, 0.0);
            ends(inside + low, inside + low + whole)
        }
        _ => panic!("no sides: {shape:?}"),
    }
}

/// The same in the model, for the outside of the material.
pub(super) fn in_model(instance: &Instance, (point, normal): (DVec3, DVec3)) -> (DVec3, DVec3) {
    let m = instance.placement;
    let across = (m.inverse().transpose() * normal.extend(0.0)).truncate();
    let across = across.normalize();
    let outside = if instance.subtracted { -across } else { across };
    (m.transform_point3(point), outside)
}

/// What comes before the object, and the object, with the sizes written in
/// different ways.
const SHAPES: [(&str, &str); 14] = [
    ("", "cube([10, 20, 30]);"),
    ("", "cube([10, 20, 30], center = true);"),
    ("", "cube(size = 20);"),
    ("", "translate([1, 2, 3]) cube(20, center = true);"),
    ("x = 10;", "cube([x, 20, 30]);"),
    ("x = 12;", "cube([x - 2, 2 * x, 30 + 1], center = true);"),
    ("size = [10, 20, 30];", "cube(size);"),
    ("", "cylinder(h = 20, r = 5, $fn = 32);"),
    ("", "cylinder(20, 5, 3, center = true, $fn = 32);"),
    ("h = 10;", "cylinder(h = h, d = 10, $fn = 32);"),
    ("", "linear_extrude(10) square([10, 20]);"),
    (
        "h = 5;",
        "linear_extrude(height = 2 * h, center = true) square([10, 20]);",
    ),
    ("", "linear_extrude(20, scale = 0.5) square([10, 20]);"),
    (
        "",
        "linear_extrude(height = 10, v = [0, 1, 2]) square([10, 20]);",
    ),
];

#[test]
fn every_side_of_every_shape() {
    for (definitions, code) in SHAPES {
        for parent in PARENTS.into_iter().chain(STRETCHING) {
            let text = format!("{definitions}\n{}\n", parent.replace('@', code));
            let before = model(&text);
            let instance = before.provenance.instances()[0];
            for side in sides(&instance.shape) {
                let (point, normal) = in_model(&instance, side);
                for distance in [2.0, -1.5] {
                    check_size(&before, point, normal, distance);
                }
            }
        }
    }
}

#[test]
fn every_side_of_a_hole() {
    for (definitions, code) in SHAPES {
        let text = format!(
            "{definitions}\ndifference() {{\n  cube(100, center = true);\n  \
             translate([3, 4, 5]) rotate([10, 20, 30]) {code}\n}}\n"
        );
        let before = model(&text);
        let instances = before.provenance.instances();
        let hole = *instances.iter().find(|i| i.subtracted).expect("hole");
        for side in sides(&hole.shape) {
            let (point, normal) = in_model(&hole, side);
            for distance in [2.0, -1.5] {
                check_size(&before, point, normal, distance);
            }
        }
    }
}

/// The new text after pulling the face at a point.
#[track_caller]
fn pulled(text: &str, point: [f64; 3], normal: DVec3, distance: f64) -> String {
    let outcome = check_size(&model(text), point.into(), normal, distance);
    outcome.after.text
}

#[test]
fn the_code_is_what_a_person_would_write() {
    let (up, down) = (DVec3::Z, -DVec3::Z);
    let cube = "cube([10, 20, 30]);";
    assert_eq!(
        pulled(cube, [3.0, 4.0, 30.0], up, 5.0),
        "cube([10, 20, 35]);"
    );
    assert_eq!(
        pulled(cube, [3.0, 4.0, 0.0], down, 5.0),
        "translate([0, 0, -5]) cube([10, 20, 35]);"
    );
    let centered = "cube([10, 20, 30], center = true);";
    assert_eq!(
        pulled(centered, [3.0, 4.0, 15.0], up, 5.0),
        "translate([0, 0, 2.5]) cube([10, 20, 35], center = true);"
    );
    // The movement adds up with the one that is already there.
    assert_eq!(
        pulled(
            "translate([1, 2, 3]) cube(10);",
            [1.0, 6.0, 7.0],
            -DVec3::X,
            1.0
        ),
        "translate([0, 2, 3]) cube([11, 10, 10]);"
    );
    // Scaled twice: half of it.
    assert_eq!(
        pulled("scale(2) cube(10);", [3.0, 4.0, 20.0], up, 5.0),
        "scale(2) cube([10, 10, 12.5]);"
    );
    assert_eq!(
        pulled("w = 4;\ncube([9, 9, 3 * w]);", [3.0, 4.0, 12.0], up, 0.5),
        "w = 4;\ncube([9, 9, 3 * w + 0.5]);"
    );
}

#[test]
fn what_happens_to_a_calculated_size() {
    let before = model("w = 4;\ncube([9, 9, 3 * w]);");
    let top = before.face(DVec3::new(3.0, 4.0, 12.0), DVec3::Z);
    let said = |distance: f64| {
        before.with_target(&[top], |target| {
            PushPull::by(distance).description(target).remove(0)
        })
    };
    assert_eq!(said(0.0), "Z size = 3 * w");
    assert_eq!(said(2.0), "Z size = 3 * w + 2");
    assert_eq!(said(-2.0), "Z size = 3 * w − 2");
}

#[test]
fn variables_change_where_they_are_defined() {
    let text = "width = 20; // [10:50]\ncube([width, 5, width]);\n";
    let before = model(text);
    let tool = PushPull::by(5.0);
    let point = DVec3::new(3.0, 2.0, 20.0);
    let outcome = check(&before, point, DVec3::Z, 5.0, &tool);
    assert_eq!(
        outcome.after.text,
        "width = 25; // [10:50]\ncube([width, 5, width]);\n"
    );
    assert_eq!(
        outcome.said,
        [
            "width = 20 → 25",
            "width is also used in another place.",
            "width is one of the parameters of the model."
        ]
    );
}

#[test]
fn copies_are_counted() {
    let text = "module leg(h) { cube([5, 5, h]); }\nleg(10);\ntranslate([20, 0, 0]) leg(10);\n";
    let point = DVec3::new(3.0, 2.0, 10.0);
    let outcome = check_size(&model(text), point, DVec3::Z, 2.0);
    assert_eq!(outcome.change.copies, 2);
    assert!(outcome.after.text.contains("cube([5, 5, h + 2]);"));
    assert!(outcome.said.iter().any(|line| line.contains("2 copies")));
}

/// Pulls the wall of a cylinder seen from a point in a direction.
#[track_caller]
fn wall(text: &str, from: [f64; 3], direction: DVec3, distance: f64) -> String {
    let before = model(text);
    let (point, triangle) = before.seen(from.into(), direction).expect("wall");
    let normal = before.mesh.face_normal(triangle);
    let tool = PushPull::by(distance);
    let outcome = check(&before, point, normal, distance, &tool);
    assert!(matches!(outcome.change.follow, Follow::Statement(_)));
    outcome.after.text
}

#[test]
fn the_side_of_a_cylinder_changes_its_radius() {
    // Towards the middle of a side, which is flat.
    let out = |sides: f64| {
        let (s, c) = (std::f64::consts::PI / sides).sin_cos();
        DVec3::new(c, s, 0.0)
    };
    let outside = |text: &str, sides: f64, distance: f64| {
        let direction = out(sides);
        let from = direction * 50.0 + DVec3::Z * 5.1;
        wall(text, from.to_array(), -direction, distance)
    };
    // The sides are a little nearer to the axis than the radius, and stay so.
    let same = |found: String, expected: &str| assert_eq!(found, expected);
    // With few sides they are flat faces, and end up exactly there.
    let hexagon = outside("cylinder(h = 10, r = 5, $fn = 6);", 6.0, 2.0);
    let radius = format_radius(5.0 + 2.0 / (std::f64::consts::PI / 6.0).cos());
    same(
        hexagon,
        &format!("cylinder(h = 10, r = {radius}, $fn = 6);"),
    );

    let tool = |text: &str, sides: f64, distance: f64| {
        let before = model(text);
        let direction = out(sides);
        let from = direction * 50.0 + DVec3::Z * 5.1;
        let (_, triangle) = before.seen(from, -direction).expect("wall");
        let face = before.topology.face_of(triangle).expect("face");
        let tool = PushPull::by(distance);
        let change = before.with_target(&[face], |target| {
            assert_eq!(tool.availability(target), Ok(()));
            assert!(matches!(tool.preview(target), Some(Preview::Mesh(_))));
            tool.edit(target, text).expect("edit")
        });
        apply_edits(text, &change.edits).expect("apply")
    };
    let round = "cylinder(h = 10, r = 5, $fn = 64);";
    same(tool(round, 64.0, 2.0), "cylinder(h = 10, r = 7, $fn = 64);");
    same(
        tool("cylinder(h = 10, d = 10, $fn = 64);", 64.0, -1.0),
        "cylinder(h = 10, d = 8, $fn = 64);",
    );
    same(
        tool("cylinder(10, 5, 5, $fn = 64);", 64.0, 1.0),
        "cylinder(10, 6, 6, $fn = 64);",
    );
    // Both radii come from one formula, which changes once.
    same(
        tool(
            "w = 2;\nr = 2 * w;\ncylinder(10, r, r, $fn = 64);",
            64.0,
            1.0,
        ),
        "w = 2;\nr = 2 * w + 1;\ncylinder(10, r, r, $fn = 64);",
    );
}

fn format_radius(radius: f64) -> String {
    scad_syntax::edit::format_number(radius)
}

#[test]
fn pulling_the_wall_of_a_round_hole_makes_it_smaller() {
    let text = "difference() {\n  cube(40, center = true);\n  \
                cylinder(h = 99, r = 5, center = true, $fn = 64);\n}\n";
    let before = model(text);
    let (_, triangle) = before
        .seen(DVec3::new(0.0, 0.0, 1.1), DVec3::new(1.0, 0.03, 0.0))
        .expect("wall");
    let face = before.topology.face_of(triangle).expect("face");
    let tool = PushPull::by(2.0);
    let edits = before.with_target(&[face], |t| tool.edit(t, text).expect("edit").edits);
    let after = apply_edits(text, &edits).expect("apply");
    assert!(after.contains("r = 3,"), "{after}");
}

/// Adds or cuts a piece at a face, and checks the volume when the piece is all
/// in the air or all in the material.
#[track_caller]
fn check_piece(before: &Model, point: DVec3, normal: DVec3, distance: f64) -> Outcome {
    let tool = PushPull::piece(distance, REVISION);
    let area = before.topology.faces()[before.face(point, normal)].area;
    let outcome = check(before, point, normal, distance, &tool);
    let change = outcome.after.mesh.volume() - before.mesh.volume();
    assert!(
        (change - area * distance).abs() < 0.05,
        "volume {change} instead of {}: {}",
        area * distance,
        outcome.after.text
    );
    let Follow::Beside { moved, .. } = outcome.change.follow else {
        panic!("not a new piece: {}", outcome.after.text);
    };
    assert!(moved.abs_diff_eq(normal * distance, 1e-9));
    outcome
}

#[test]
fn a_new_piece_instead_of_a_size() {
    let before = model("cube([10, 20, 30]);\n");
    let top = DVec3::new(3.0, 4.0, 30.0);
    let outcome = check_piece(&before, top, DVec3::Z, 5.0);
    assert_eq!(
        outcome.after.text,
        "union() {\n    cube([10, 20, 30]);\n    \
         translate([0, 0, 29.99]) linear_extrude(5.01) square([10, 20]);\n}\n"
    );
    assert!(outcome.after.text[outcome.followed].starts_with("translate("));

    // Another one goes in the same union, and the piece has a size.
    let side = DVec3::new(10.0, 4.0, 7.0);
    let second = check_piece(&outcome.after, side, DVec3::X, 2.0);
    let text = &second.after.text;
    assert_eq!(text.matches("union()").count(), 1);
    assert!(text.contains("translate([9.99, 0, 0]) rotate([90, 0, 90]) linear_extrude(2.01)"));
    let higher = top + DVec3::Z * 5.0;
    let third = check_size(&second.after, higher, DVec3::Z, 1.0);
    assert!(third.after.text.contains("linear_extrude(6.01)"));
}

#[test]
fn a_cut() {
    let before = model("cube(10);\n");
    let side = DVec3::new(10.0, 4.0, 7.0);
    let outcome = check_piece(&before, side, DVec3::X, -2.0);
    assert_eq!(
        outcome.after.text,
        "difference() {\n    cube(10);\n    \
         translate([8, 0, 0]) rotate([90, 0, 90]) linear_extrude(2.01) square([10, 10]);\n}\n"
    );
    let below = DVec3::new(3.0, 4.0, 0.0);
    let second = check_piece(&outcome.after, below, -DVec3::Z, -1.0);
    assert_eq!(second.after.text.matches("difference()").count(), 1);
}

#[test]
fn holes_stay_open_in_a_new_piece() {
    let round = "difference() {\n  cube([40, 30, 5]);\n  \
                 translate([10, 10, -1]) cylinder(r = 4, h = 9, $fn = 32);\n}\n";
    let top = DVec3::new(30.0, 20.0, 5.0);
    let outcome = check_piece(&model(round), top, DVec3::Z, 3.0);
    let text = &outcome.after.text;
    assert!(text.contains("translate([10, 10]) circle(r = 4, $fn = 32);"));
    check_piece(&model(round), top, DVec3::Z, -2.0);

    let triangle = "difference() {\n  cube([40, 30, 5]);\n  translate([5, 5, -1]) \
                    linear_extrude(9) polygon([[0, 0], [9, 0], [0, 9]]);\n}\n";
    let outcome = check_piece(&model(triangle), top, DVec3::Z, 3.0);
    assert!(outcome.after.text.contains("paths = ["));
}

#[test]
fn faces_without_a_size_get_a_new_piece() {
    // The slanting wall of an extrusion.
    let wedge = "linear_extrude(10) polygon([[0, 0], [20, 0], [0, 15]]);";
    let slope = DVec3::new(0.6, 0.8, 0.0);
    for parent in PARENTS {
        let before = model(&parent.replace('@', wedge));
        let instance = before.provenance.instances()[0];
        let side = (DVec3::new(10.0, 7.5, 5.1), slope);
        let (point, normal) = in_model(&instance, side);
        let tool = PushPull::by(3.0);
        let outcome = check(&before, point, normal, 3.0, &tool);
        assert!(matches!(outcome.change.follow, Follow::Beside { .. }));
        assert!(outcome.said[0].contains("no size"));
        check(&before, point, normal, -2.0, &PushPull::by(-2.0));
    }
    // A shape whose size is decided around it.
    let resized = model("resize([30, 0, 0]) cube(10);");
    let point = DVec3::new(30.0, 4.0, 3.0);
    let outcome = check(&resized, point, DVec3::X, 2.0, &PushPull::by(2.0));
    assert!(outcome.after.text.starts_with("union()"));
    // A shape made of others.
    let hull = model("hull() { cube(10); translate([20, 0, 0]) cube(10); }");
    let outcome = check(
        &hull,
        DVec3::new(9.0, 4.0, 10.0),
        DVec3::Z,
        2.0,
        &PushPull::by(2.0),
    );
    assert!(outcome.after.text.starts_with("union()"));
}

#[test]
fn reasons_for_not_working() {
    let reason = |text: &str, from: DVec3, direction: DVec3| {
        let model = model(text);
        let (_, triangle) = model.seen(from, direction).expect("face");
        let face = model.topology.face_of(triangle).expect("face");
        model.with_target(&[face], |t| PushPull::by(1.0).availability(t))
    };
    let side = |text: &str| reason(text, DVec3::new(50.0, 0.3, 4.0), -DVec3::X);
    assert!(side("sphere(10, $fn = 64);").is_err_and(|r| r.contains("Only flat")));
    assert!(side("cylinder(10, 5, 3, $fn = 64);").is_err());
    assert!(side("linear_extrude(10) circle(5, $fn = 64);").is_err_and(|r| r.contains("no size")));

    // Nothing selected: the tool can be chosen, and says what to click.
    let object: Result<Object, String> = Err(String::new());
    let target = Target {
        object: &object,
        second: &object,
        elements: None,
        code: None,
    };
    let tool = PushPull::by(1.0);
    assert_eq!(tool.availability(&target), Ok(()));
    assert!(tool.edit(&target, "").is_err());
    assert!(tool.handles(&target).is_empty());

    // Too far.
    let cube = model("cube(10);");
    let top = cube.face(DVec3::new(3.0, 4.0, 10.0), DVec3::Z);
    cube.with_target(&[top], |t| {
        assert!(PushPull::by(-10.0).edit(t, "cube(10);").is_err());
    });
    // Two faces.
    let side = cube.face(DVec3::new(10.0, 4.0, 3.0), DVec3::X);
    cube.with_target(&[top, side], |t| {
        assert!(PushPull::by(1.0).availability(t).is_err());
    });
}

#[test]
fn code_that_cannot_be_changed() {
    let cube = model("w = 10;\ncube([5, 5, w]);");
    let top = cube.face(DVec3::new(3.0, 4.0, 10.0), DVec3::Z);
    cube.with_target(&[top], |target| {
        // The model was made with another value, from the Customizer.
        let code = target.code.map(|code| Code {
            text: "w = 25;\ncube([5, 5, w]);",
            ..code
        });
        let target = Target { code, ..*target };
        let tool = PushPull::by(1.0);
        assert!(tool.description(&target)[0].contains("w is 25 in the code"));
        let change = tool
            .edit(&target, "w = 25;\ncube([5, 5, w]);")
            .expect("edit");
        assert!(matches!(change.follow, Follow::Beside { .. }));

        // The code is in another file.
        let code = target.code.map(|code| Code {
            path: Path::new("other.scad"),
            ..code
        });
        let target = Target { code, ..target };
        let reason = PushPull::by(1.0).availability(&target);
        assert!(reason.is_err_and(|reason| reason.contains(FILE)));
    });
}

#[test]
fn dragging_goes_by_steps() {
    let cube = model("cube(10);");
    let top = cube.face(DVec3::new(3.0, 4.0, 10.0), DVec3::Z);
    cube.with_target(&[top], |target| {
        let drag = |amount: f64, fine: bool, started: bool| Drag {
            started,
            amount,
            grip: 10.0,
            moved: DVec3::ZERO,
            fine,
        };
        let mut tool = PushPull::default();
        assert_eq!(tool.preview(target), None);
        let arrow = tool.handles(target)[0];
        assert!(arrow.axis.abs_diff_eq(DVec3::Z, 1e-9));
        assert!(arrow.origin.abs_diff_eq(DVec3::new(5.0, 5.0, 10.0), 1e-6));
        tool.drag(0, &drag(0.0, false, true), target);
        tool.drag(0, &drag(3.4, false, false), target);
        assert!((tool.handles(target)[0].origin.z - 13.0).abs() < 1e-6);
        tool.drag(0, &drag(3.42, true, false), target);
        let text = |tool: &PushPull| {
            let change = tool.edit(target, "cube(10);").expect("edit");
            apply_edits("cube(10);", &change.edits).expect("apply")
        };
        assert_eq!(text(&tool), "cube([10, 10, 13.4]);");
        tool.reset();
        assert_eq!(text(&tool), "cube(10);");
    });
}

#[test]
fn the_face_stays_selected() {
    // What `ViewerApp::apply_result` gives to the selection of faces.
    let before = model("cube(10);\n");
    let point = DVec3::new(0.0, 4.0, 3.0);
    let outcome = check_size(&before, point, -DVec3::X, 3.0);
    let (object, motion) = outcome
        .after
        .provenance
        .continuation(
            &before.provenance,
            0,
            Path::new(FILE),
            &outcome.change.edits,
        )
        .expect("continuation");
    assert_eq!(object, 0);
    let moved = DMat4::from_translation(DVec3::new(-3.0, 0.0, 0.0));
    assert!(motion.abs_diff_eq(moved, 1e-9));
}
