//! From selected edges to the new code, evaluated again: the material that is
//! taken away or added must have the exact volume of the roundings.

use std::f64::consts::PI;

use geometry::glam::{DVec2, DVec3};
use geometry::topology::EdgeKind;
use scad_syntax::edit::apply_edits;

use super::super::gizmo::Drag;
use super::super::push_pull_tests::{Model, model};
use super::super::tests::{PARENTS, STRETCHING};
use super::super::{Follow, Preview, Target, Tool};
use super::{Fillet, Shape, plan::analyze};
use crate::elements::PickMode;

/// `$fn` of the generated code, when the file sets none.
const SIDES: f64 = 64.0;

impl Model {
    /// The edge that passes through a point.
    #[track_caller]
    fn edge(&self, point: [f64; 3]) -> usize {
        let point = DVec3::from(point);
        let distance = |[a, b]: [DVec3; 2]| {
            let along = b - a;
            let t = (point - a).dot(along) / along.length_squared();
            (a + along * t.clamp(0.0, 1.0)).distance(point)
        };
        self.topology
            .edges()
            .iter()
            .position(|edge| edge.segments().any(|s| distance(s) < 1e-3))
            .unwrap_or_else(|| panic!("no edge at {point}: {}", self.text))
    }

    fn with_edges<T>(&self, edges: &[usize], run: impl FnOnce(&Target<'_>) -> T) -> T {
        self.with_elements(PickMode::Edge, edges, run)
    }
}

struct Outcome {
    after: Model,
    copies: usize,
    /// Of the solid; negative when material is taken away.
    change: f64,
}

#[track_caller]
fn apply(before: &Model, edges: &[usize], tool: &Fillet) -> Outcome {
    let (change, preview) = before.with_edges(edges, |target| {
        assert_eq!(tool.availability(target), Ok(()));
        (tool.edit(target, &before.text), tool.preview(target))
    });
    let change = change.unwrap_or_else(|reason| panic!("{reason}: {}", before.text));
    assert_eq!(change.follow, Follow::Nothing);
    let after = model(&apply_edits(&before.text, &change.edits).expect("apply"));

    let Some(Preview::Mesh(preview)) = preview else {
        panic!("no preview: {}", after.text);
    };
    // What the preview shows is where the solid changes.
    let size = before.mesh.bounds().size().length();
    let shown = preview.bounds();
    let around = before.mesh.bounds();
    assert!((around.min - shown.min).max_element() < size * 0.01 + tool.size);
    assert!((shown.max - around.max).max_element() < size * 0.01 + tool.size);
    Outcome {
        copies: change.copies,
        change: after.mesh.volume() - before.mesh.volume(),
        after,
    }
}

/// Fillets and chamfers of some edges, which must change the volume by the
/// area that `area` gives times `length`.
#[track_caller]
fn check(text: &str, points: &[[f64; 3]], turn: f64, size: f64, length: f64) {
    let before = model(text);
    let edges: Vec<usize> = points.iter().map(|p| before.edge(*p)).collect();
    for shape in [Shape::Fillet, Shape::Chamfer] {
        let outcome = apply(&before, &edges, &Fillet::with(shape, size, false));
        let expected = section(shape, turn, size) * length;
        near(outcome.change, expected, &outcome.after.text);
    }
}

#[track_caller]
fn near(found: f64, expected: f64, text: &str) {
    assert!(
        (found - expected).abs() < 2e-3 * expected.abs() + 1e-3,
        "{found} instead of {expected}: {text}"
    );
}

/// Area between an edge and its rounding; `turn`: degrees between the
/// directions of the faces.
fn section(shape: Shape, turn: f64, size: f64) -> f64 {
    let turn = turn.to_radians();
    let area = match shape {
        Shape::Fillet => {
            let steps = (turn / (2.0 * PI) * SIDES - 1e-9).ceil();
            (turn / 2.0).tan() - steps / 2.0 * (turn / steps).sin()
        }
        Shape::Chamfer => turn.sin() / 2.0,
    };
    area * size * size
}

#[test]
fn the_code_is_readable() {
    let before = model("cube([20, 30, 10]);\n");
    let edge = before.edge([20.0, 30.0, 5.0]);
    let outcome = apply(&before, &[edge], &Fillet::with(Shape::Fillet, 3.0, false));
    let text = &outcome.after.text;
    assert!(
        text.starts_with(
            "difference() {\n    cube([20, 30, 10]);\n    \
             fillet_edge([20, 30, 0], [20, 30, 10], [1, 0, 0], [0, 1, 0], 3, $fn = 64);\n}\n"
        ),
        "{text}"
    );
    assert_eq!(text.matches("module ").count(), 1);

    // Another edge goes in the same operation, and uses the same module.
    let edge = outcome.after.edge([0.0, 0.0, 5.0]);
    let second = apply(
        &outcome.after,
        &[edge],
        &Fillet::with(Shape::Fillet, 2.0, false),
    );
    let text = &second.after.text;
    assert_eq!(text.matches("difference()").count(), 1, "{text}");
    assert_eq!(text.matches("module fillet_edge(").count(), 1);
    near(
        second.change,
        -section(Shape::Fillet, 90.0, 2.0) * 10.0,
        text,
    );
}

#[test]
fn positions_follow_the_variables() {
    let text = "w = 20;\nd = 30;\ncube([w, d + 1, 10]);\n";
    let before = model(text);
    let edge = before.edge([20.0, 31.0, 5.0]);
    let outcome = apply(&before, &[edge], &Fillet::with(Shape::Chamfer, 3.0, false));
    let new = &outcome.after.text;
    assert!(
        new.contains("chamfer_edge([w, d + 1, 0], [w, d + 1, 10],"),
        "{new}"
    );
    let wider = model(&new.replace("w = 20", "w = 40"));
    near(wider.mesh.volume(), (40.0 * 31.0 - 4.5) * 10.0, new);
}

#[test]
fn outer_edges() {
    let cube = "cube([20, 30, 10]);";
    check(cube, &[[20.0, 0.0, 5.0]], 90.0, 3.0, -10.0);
    check(cube, &[[10.0, 0.0, 10.0]], 90.0, 3.0, -20.0);
    check(cube, &[[0.0, 9.0, 0.0]], 90.0, 3.0, -30.0);
    // The corners of a triangle: the material is narrower than the turn.
    let wedge = "linear_extrude(10) polygon([[0, 0], [40, 0], [0, 30]]);";
    check(wedge, &[[0.0, 0.0, 5.0]], 90.0, 2.0, -10.0);
    let sharp = 180.0 - (30.0_f64 / 40.0).atan().to_degrees();
    check(wedge, &[[40.0, 0.0, 5.0]], sharp, 2.0, -10.0);
    let other = 180.0 - (40.0_f64 / 30.0).atan().to_degrees();
    check(wedge, &[[0.0, 30.0, 5.0]], other, 2.0, -10.0);
    // An obtuse one.
    let hexagon = "cylinder(h = 10, r = 20, $fn = 6);";
    check(hexagon, &[[20.0, 0.0, 5.0]], 60.0, 3.0, -10.0);
}

#[test]
fn inner_edges() {
    let l = "linear_extrude(10) polygon([[0, 0], [30, 0], [30, 10], [10, 10], [10, 30], [0, 30]]);";
    check(l, &[[10.0, 10.0, 5.0]], 90.0, 3.0, 10.0);
    // Between two objects, the ends against nothing or against a wall.
    let boxes = "cube([30, 30, 5]);\ntranslate([10, 10, 0]) cube([10, 10, 20]);\n";
    check(boxes, &[[15.0, 10.0, 5.0]], 90.0, 3.0, 10.0);
    let wall = "cube([30, 30, 5]);\ncube([30, 5, 20]);\n";
    check(wall, &[[15.0, 5.0, 5.0]], 90.0, 3.0, 30.0);
    // The bottom of a pocket: what makes the pocket gets smaller.
    let pocket = "difference() {\n  cube(40);\n  translate([10, 10, 20]) cube(21);\n}\n";
    check(pocket, &[[10.0, 10.0, 30.0]], 90.0, 3.0, 20.0);
    // An edge that stands on something.
    check(boxes, &[[10.0, 10.0, 15.0]], 90.0, 3.0, -15.0);
}

#[test]
fn inside_other_things() {
    for parent in PARENTS {
        let text = parent.replace('@', "cube([20, 30, 10]);");
        let before = model(&text);
        let placement = before.provenance.instances()[0].placement;
        let point = placement.transform_point3(DVec3::new(20.0, 30.0, 5.0));
        let scale = placement.transform_vector3(DVec3::Z).length();
        let edge = before.edge(point.to_array());
        for shape in [Shape::Fillet, Shape::Chamfer] {
            let outcome = apply(&before, &[edge], &Fillet::with(shape, 3.0, false));
            let one = -section(shape, 90.0, 3.0) * 10.0 * scale;
            near(
                outcome.change,
                one * outcome.copies as f64,
                &outcome.after.text,
            );
        }
    }
    // Where a radius would not stay round, the code goes outside.
    for parent in STRETCHING {
        let before = model(&parent.replace('@', "cube([20, 30, 10]);"));
        let placement = before.provenance.instances()[0].placement;
        let point = placement.transform_point3(DVec3::new(20.0, 30.0, 5.0));
        let edge = before.edge(point.to_array());
        let outcome = apply(&before, &[edge], &Fillet::with(Shape::Fillet, 1.0, false));
        assert!(outcome.change < 0.0, "{}", outcome.after.text);
    }
}

#[test]
fn copies_change_together() {
    let text = "for (x = [0:30:60]) translate([x, 0, 0]) cube([20, 30, 10]);\n";
    let before = model(text);
    let one = before.edge([20.0, 30.0, 5.0]);
    let tool = Fillet::with(Shape::Fillet, 3.0, false);
    let outcome = apply(&before, &[one], &tool);
    assert_eq!(outcome.copies, 3);
    let expected = -3.0 * 10.0 * section(Shape::Fillet, 90.0, 3.0);
    near(outcome.change, expected, &outcome.after.text);
    // Different objects, not copies: only the edge that was clicked changes.
    let different = model("for (x = [0:30:60]) linear_extrude(10) translate([x, 0]) square(20);\n");
    let edge = different.edge([50.0, 20.0, 5.0]);
    let single = apply(
        &different,
        &[edge],
        &Fillet::with(Shape::Fillet, 3.0, false),
    );
    assert_eq!(single.copies, 1);
    near(single.change, expected / 3.0, &single.after.text);
    // The same edge of two copies is written once.
    let other = before.edge([50.0, 30.0, 5.0]);
    let both = apply(&before, &[one, other], &tool);
    assert_eq!(both.after.text, outcome.after.text);
}

/// Volume of a polygon (distance from the axis, height) turned around the axis
/// in a number of steps.
fn turned(points: &[DVec2], sides: f64) -> f64 {
    let moment: f64 = (0..points.len())
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            a.perp_dot(b) * (a.x + b.x) / 6.0
        })
        .sum();
    moment.abs() * sides * (2.0 * PI / sides).sin()
}

/// Section of the rounding of a round edge at `radius` from the axis; `side`: 1
/// when the rounding is nearer to the axis, -1 when it is farther.
fn rim_section(shape: Shape, radius: f64, size: f64, side: f64, sides: f64) -> Vec<DVec2> {
    let steps = match shape {
        Shape::Fillet => (sides / 4.0).ceil(),
        Shape::Chamfer => 1.0,
    };
    let mut points = vec![DVec2::new(radius, 0.0)];
    points.extend((0..=steps as u32).map(|i| {
        let (s, c) = (f64::from(i) * PI / 2.0 / steps).sin_cos();
        DVec2::new(radius - side * size * (1.0 - s), -size * (1.0 - c))
    }));
    points
}

#[test]
fn round_edges() {
    let rim = |text: &str, point: [f64; 3], radius: f64, side: f64, sign: f64| {
        let before = model(text);
        let edge = before.edge(point);
        assert!(matches!(
            before.topology.edges()[edge].kind,
            EdgeKind::Circle { .. }
        ));
        for shape in [Shape::Fillet, Shape::Chamfer] {
            let outcome = apply(&before, &[edge], &Fillet::with(shape, 2.0, false));
            let points = rim_section(shape, radius, 2.0, side, 48.0);
            near(
                outcome.change,
                sign * turned(&points, 48.0),
                &outcome.after.text,
            );
        }
    };
    let post = "cylinder(h = 20, r = 10, $fn = 48);";
    rim(post, [10.0, 0.0, 20.0], 10.0, 1.0, -1.0);
    rim(post, [10.0, 0.0, 0.0], 10.0, 1.0, -1.0);
    let turned_post = "rotate([90, 0, 0]) cylinder(h = 20, r = 10, center = true, $fn = 48);";
    rim(turned_post, [10.0, -10.0, 0.0], 10.0, 1.0, -1.0);
    // The mouth of a hole, and the bottom of one that does not go through.
    let hole = "difference() {\n  cube([40, 40, 10]);\n  translate([20, 20, -1]) \
                cylinder(h = 12, r = 10, $fn = 48);\n}\n";
    rim(hole, [30.0, 20.0, 10.0], 10.0, -1.0, -1.0);
    let blind = "difference() {\n  cube([40, 40, 10]);\n  translate([20, 20, 4]) \
                 cylinder(h = 12, r = 10, $fn = 48);\n}\n";
    rim(blind, [30.0, 20.0, 4.0], 10.0, 1.0, 1.0);
    // Where a post stands on a plate.
    let standing = "cube([40, 40, 5]);\ntranslate([20, 20, 0]) cylinder(h = 20, r = 10, $fn = 48);";
    rim(standing, [30.0, 20.0, 5.0], 10.0, -1.0, 1.0);
}

#[test]
fn a_box_with_all_its_edges_rounded() {
    let before = model("translate([5, 5, 5]) cube(20);\n");
    let all: Vec<usize> = (0..before.topology.edges().len()).collect();
    assert_eq!(all.len(), 12);
    let outcome = apply(&before, &all, &Fillet::with(Shape::Fillet, 3.0, false));
    let (inside, r) = (20.0 - 6.0, 3.0);
    let round = f64::powi(inside, 3)
        + 6.0 * inside * inside * r
        + 3.0 * PI * inside * r * r
        + 4.0 / 3.0 * PI * f64::powi(r, 3);
    let removed = 8000.0 - round;
    assert!(
        (outcome.change + removed).abs() < 0.02 * removed,
        "{} instead of -{removed}",
        outcome.change
    );
    assert_eq!(outcome.after.text.matches("fillet_corner(").count(), 9);
    // Nothing is left of the old corners.
    let bounds = outcome.after.mesh.bounds();
    assert!(bounds.size().abs_diff_eq(DVec3::splat(20.0), 1e-6));
    let corner = outcome.after.mesh.vertices.iter();
    let nearest = corner.fold(f64::INFINITY, |d, v| d.min(v.distance(DVec3::splat(5.0))));
    assert!(
        (nearest - r * (3.0_f64.sqrt() - 1.0)).abs() < 0.05,
        "{nearest}"
    );
}

#[test]
fn all_the_vertical_edges_with_offset() {
    let rounded = |text: &str, point: [f64; 3]| {
        let before = model(text);
        let edge = before.edge(point);
        apply(&before, &[edge], &Fillet::with(Shape::Fillet, 3.0, true))
    };
    let area = section(Shape::Fillet, 90.0, 3.0);
    let outcome = rounded("linear_extrude(10) square([20, 30]);", [20.0, 30.0, 5.0]);
    assert_eq!(
        outcome.after.text,
        "linear_extrude(10) offset(r = 3, $fn = 64) offset(delta = -3) square([20, 30]);"
    );
    near(outcome.change, -40.0 * area, &outcome.after.text);

    let l = "linear_extrude(10) polygon([[0, 0], [30, 0], [30, 10], [10, 10], [10, 30], [0, 30]]);";
    let inner = rounded(l, [10.0, 10.0, 5.0]);
    near(inner.change, 10.0 * area, &inner.after.text);
    let outer = rounded(l, [0.0, 0.0, 5.0]);
    near(outer.change, -50.0 * area, &outer.after.text);
}

#[test]
fn limits() {
    let largest = |text: &str, points: &[[f64; 3]]| {
        let model = model(text);
        let edges: Vec<usize> = points.iter().map(|p| model.edge(*p)).collect();
        model.with_edges(&edges, |target| {
            let code = target.code.expect("code");
            let picked = target.elements.expect("edges");
            let analysis = analyze(&code, &picked);
            analysis.picked.expect("plan").largest(Shape::Fillet)
        })
    };
    let cube = "cube([20, 30, 10]);";
    assert_eq!(largest(cube, &[[20.0, 30.0, 5.0]]), 20.0);
    assert_eq!(largest(cube, &[[20.0, 30.0, 5.0], [0.0, 30.0, 5.0]]), 10.0);
    let post = "cylinder(h = 20, r = 10, $fn = 48);";
    assert!((largest(post, &[[10.0, 0.0, 20.0]]) - 10.0).abs() < 0.03);

    // At the bottom of a trench whose ends lean over it.
    let trench = "difference() {\n  cube([40, 40, 20]);\n  translate([0, 30, 0]) rotate([90, 0, 0]) \
                  linear_extrude(20) polygon([[10, 5], [20, 5], [16, 9], [14, 9]]);\n}\n";
    let bottom = [15.0, 30.0, 5.0];
    let limit = largest(trench, &[bottom]);
    assert!((4.0..=5.0).contains(&limit), "{limit}");
    let deep = model(trench);
    let small = Fillet::with(Shape::Fillet, 1.0, false);
    assert!(apply(&deep, &[deep.edge(bottom)], &small).change > 0.0);

    let before = model(cube);
    let edge = before.edge([20.0, 30.0, 5.0]);
    before.with_edges(&[edge], |target| {
        let tool = Fillet::with(Shape::Fillet, 25.0, false);
        assert!(tool.preview(target).is_none());
        assert!(tool.edit(target, cube).is_err_and(|r| r.contains("20 mm")));
    });
}

#[test]
fn reasons_for_not_working() {
    let reason = |text: &str, point: [f64; 3]| {
        let model = model(text);
        let edge = model.edge(point);
        let tool = Fillet::with(Shape::Fillet, 1.0, false);
        model.with_edges(&[edge], |target| {
            assert_eq!(tool.availability(target), Ok(()));
            assert!(tool.handles(target).is_empty());
            tool.edit(target, text).expect_err("a reason")
        })
    };
    let cone = reason(
        "cylinder(h = 10, r1 = 10, r2 = 5, $fn = 48);",
        [10.0, 0.0, 0.0],
    );
    assert!(cone.contains("curved surface"), "{cone}");
}

#[test]
fn dragging_and_cancelling() {
    let text = "cube([20, 30, 10]);";
    let before = model(text);
    let edge = before.edge([20.0, 30.0, 5.0]);
    before.with_edges(&[edge], |target| {
        let mut tool = Fillet::default();
        let drag = |amount: f64, fine: bool, started: bool| Drag {
            started,
            amount,
            grip: 1.0,
            moved: DVec3::ZERO,
            fine,
        };
        let arrow = tool.handles(target)[0];
        let inwards = DVec3::new(-1.0, -1.0, 0.0).normalize();
        assert!(arrow.axis.abs_diff_eq(inwards, 1e-9));
        tool.drag(0, &drag(0.0, false, true), target);
        // Released at once: nothing changes.
        assert!(tool.edit(target, text).expect("edit").edits.is_empty());
        tool.drag(0, &drag(2.2, false, false), target);
        assert_eq!(tool.size, 3.0);
        tool.drag(0, &drag(2.24, true, false), target);
        assert!((tool.size - 3.2).abs() < 1e-9);
        tool.drag(0, &drag(500.0, false, false), target);
        assert_eq!(tool.size, 20.0);
        tool.reset();
        assert_eq!(tool.size, 1.0);
        // The radius of a drag that was applied stays, for the next edges.
        tool.drag(0, &drag(0.0, false, true), target);
        tool.drag(0, &drag(4.0, false, false), target);
        tool.applied();
        tool.reset();
        assert_eq!(tool.size, 5.0);
    });
}
