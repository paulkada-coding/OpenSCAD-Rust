//! From a change of a 2D shape to the new code, evaluated again: the side or
//! the point must be where it was dragged, and the others where they were.

use geometry::glam::{DVec2, DVec3};
use geometry::instance::DrawingShape;
use scad_syntax::edit::apply_edits;

use super::drawing::EditDrawing;
use super::extrude_tests::with_target;
use super::gizmo::{Drag, Handle};
use super::tests::{PARENTS, render};
use super::{Target, Tool};

const NEAR: f64 = 1e-4;

fn drag(started: bool, amount: f64, moved: DVec3) -> Drag {
    Drag {
        started,
        amount,
        grip: 0.0,
        moved,
        fine: false,
    }
}

/// Runs on the statement `code` of a text, with the tool for one of its
/// shapes.
fn on<T>(
    text: &str,
    code: &str,
    index: usize,
    run: impl FnOnce(EditDrawing, &Target<'_>) -> T,
) -> T {
    let rendered = render(text);
    with_target(&rendered, Some(code), |target| {
        let tool = EditDrawing::on(index, target.object().expect("object"));
        assert_eq!(tool.availability(target), Ok(()), "{text}");
        run(tool, target)
    })
}

fn handles(text: &str, code: &str, index: usize) -> Vec<Handle> {
    on(text, code, index, |tool, target| tool.handles(target))
}

/// The text after dragging a handle, and the statement that is selected then.
#[track_caller]
fn dragged(
    text: &str,
    code: &str,
    index: usize,
    handle: usize,
    movement: impl Fn(&Handle) -> (f64, DVec3),
) -> (String, String) {
    on(text, code, index, |mut tool, target| {
        let (amount, moved) = movement(&tool.handles(target)[handle]);
        tool.drag(handle, &drag(true, 0.0, DVec3::ZERO), target);
        assert!(tool.edit(target, text).expect("edit").edits.is_empty());
        tool.drag(handle, &drag(false, amount, moved), target);
        let change = tool.edit(target, text).expect("edit");
        let after = apply_edits(text, &change.edits).expect("apply");
        let followed = change.follow.find(&after, &change.edits);
        let followed = after[followed.expect("followed")].to_owned();
        (after, followed)
    })
}

#[test]
fn sides_go_where_they_are_dragged() {
    for parent in PARENTS {
        for shape in [
            "linear_extrude(3) translate([1, 2]) square([4, 6]);",
            "linear_extrude(3) translate([1, 2]) square([4, 6], center = true);",
            "linear_extrude(3) square(8);",
            "linear_extrude(3) difference() { square([8, 9], true); circle(1); }",
            "rotate_extrude(angle = 90) translate([10, 0]) square([4, 6]);",
        ] {
            let text = parent.replace('@', shape);
            let before = handles(&text, shape, 0);
            assert_eq!(before.len(), 4);
            for side in 0..4 {
                let (after, selected) = dragged(&text, shape, 0, side, |_| (2.0, DVec3::ZERO));
                let new = handles(&after, &selected, 0);
                let goal = before[side].origin + before[side].axis * 2.0;
                let what = format!("side {side} of {text}: {after}");
                // Only along the arrow: the middle of a side stays there.
                assert!(new[side].origin.distance(goal) < NEAR, "{what}");
                let opposite = (side + 2) % 4;
                let moved = new[opposite].origin.distance(before[opposite].origin);
                assert!(moved < NEAR, "{what}");
            }
        }
    }
}

#[test]
fn circles_keep_their_center() {
    let edited = |text: &str| dragged(text, text, 0, 0, |_| (2.0, DVec3::ZERO)).0;
    assert_eq!(
        edited("linear_extrude(3) translate([5, 5]) circle(r = 4);"),
        "linear_extrude(3) translate([5, 5]) circle(r = 6);"
    );
    // The diameter grows by twice as much.
    assert_eq!(
        edited("circle(d = 10, $fn = 64);"),
        "circle(d = 14, $fn = 64);"
    );
    // Twice as large in the model.
    assert_eq!(edited("scale(2) circle(4);"), "scale(2) circle(5);");
}

#[test]
fn points_go_where_they_are_dragged() {
    let shape = "linear_extrude(3) polygon([[0, 0], [10, 0], [10.5, 8], [0, 8]]);";
    for parent in PARENTS {
        let text = parent.replace('@', shape);
        let before = handles(&text, shape, 0);
        assert_eq!(before.len(), 4);
        // Along the sides of the polygon, nearly 3 and -2 of its millimeters.
        let x = (before[1].origin - before[0].origin) / 10.0;
        let y = (before[3].origin - before[0].origin) / 8.0;
        let (after, selected) = dragged(&text, shape, 0, 2, |_| (1.0, x * 3.1 - y * 1.9));
        assert_eq!(after, text.replace("[10.5, 8]", "[13.5, 6]"));
        let new = handles(&after, &selected, 0);
        for (index, (old, new)) in before.iter().zip(&new).enumerate() {
            let goal = if index == 2 {
                old.origin + x * 3.0 - y * 2.0
            } else {
                old.origin
            };
            assert!(new.origin.distance(goal) < NEAR, "{index} of {after}");
        }
    }
}

fn typed(text: &str, shape: DrawingShape) -> Result<String, String> {
    on(
        text,
        text.lines().last().expect("a line"),
        0,
        |tool, target| {
            let change = tool.typed(shape).edit(target, text)?;
            Ok(apply_edits(text, &change.edits).expect("apply"))
        },
    )
}

#[test]
fn typed_sizes() {
    let square = |x: f64, y: f64| DrawingShape::Square {
        size: DVec2::new(x, y),
        center: false,
    };
    for (before, size, after) in [
        ("square([10, 20]);", (12.0, 20.0), "square([12, 20]);"),
        ("square([10, 20]);", (12.0, 5.5), "square([12, 5.5]);"),
        ("square(10);", (15.0, 15.0), "square(15);"),
        ("square(10);", (30.0, 20.0), "square([30, 20]);"),
        ("square(10);", (10.0, 20.0), "square([10, 20]);"),
        ("square();", (3.0, 4.0), "square([3, 4]);"),
        ("w = 10;\nsquare(w);", (15.0, 15.0), "w = 15;\nsquare(w);"),
        (
            "w = 10;\nh = 5;\nlinear_extrude(2) square([w, h]);",
            (11.0, 6.0),
            "w = 11;\nh = 6;\nlinear_extrude(2) square([w, h]);",
        ),
    ] {
        assert_eq!(
            typed(before, square(size.0, size.1)),
            Ok(after.to_owned()),
            "{before}"
        );
    }
    // One number for both.
    for before in ["w = 10;\nsquare(w);", "w = 10;\nsquare([w, w]);"] {
        assert!(typed(before, square(11.0, 12.0)).is_err(), "{before}");
    }
}

#[test]
fn every_shape_of_an_object_can_be_chosen() {
    let text = "linear_extrude(4) difference() {\n  square([30, 20]);\n  \
                translate([5, 5]) circle(d = 4);\n  offset(1) translate([15, 5]) square(6);\n}\n";
    let statement = text.trim_end();
    let (after, selected) = dragged(text, statement, 1, 0, |_| (1.0, DVec3::ZERO));
    assert_eq!(after, text.replace("d = 4", "d = 6"));
    assert_eq!(selected, after.trim_end());
    // The left side: the opposite one stays.
    let (after, _) = dragged(text, statement, 2, 2, |_| (1.0, DVec3::ZERO));
    assert_eq!(
        after,
        text.replace(
            "translate([15, 5]) square(6)",
            "translate([14, 5]) square([7, 6])"
        )
    );
}

#[test]
fn copies_change_together() {
    let text = "r = 3;\nfor (i = [0:2]) translate([10 * i, 0]) circle(r);\ncircle(r);\n";
    on(
        text,
        "for (i = [0:2]) translate([10 * i, 0]) circle(r);",
        0,
        |mut tool, target| {
            tool.drag(0, &drag(true, 0.0, DVec3::ZERO), target);
            tool.drag(0, &drag(false, 1.0, DVec3::ZERO), target);
            let change = tool.edit(target, text).expect("edit");
            assert_eq!(change.copies, 3);
            assert_eq!(
                apply_edits(text, &change.edits).expect("apply"),
                text.replace("r = 3", "r = 4")
            );
            let said = tool.description(target);
            assert_eq!(said[0], "r = 3 → 4");
            assert!(said.iter().any(|line| line.contains("another place")));
            assert!(said.iter().any(|line| line.contains("3 copies")));

            // Cancelled: as before the drag.
            tool.drag_cancelled();
            let change = tool.edit(target, text).expect("edit");
            assert!(change.edits.is_empty());
        },
    );
}

#[test]
fn a_profile_is_shown_where_the_turn_begins() {
    let text = "translate([0, 0, 5]) rotate_extrude(angle = 90, start = 0) \
                translate([10, 0]) circle(2);";
    let handle = handles(text, text, 0)[0];
    assert!(handle.origin.distance(DVec3::new(12.0, 0.0, 5.0)) < NEAR);
    let text = "rotate_extrude(angle = 90, start = 0) polygon([[4, 0], [6, 0], [4, 9]]);";
    let top = handles(text, text, 0)[2];
    assert!(top.origin.distance(DVec3::new(4.0, 0.0, 9.0)) < NEAR);
    assert!(top.axis.y.abs() > 1.0 - 1e-9);
}

#[test]
fn shapes_that_cannot_be_changed() {
    for text in [
        "resize([20, 20, 0]) square(5);",
        "polygon([for (i = [0:5]) [cos(60 * i), sin(60 * i)]]);",
        "a = 4;\npolygon([[a, a], [2 * a, a], [a, 2 * a]]);",
    ] {
        let code = text.lines().last().expect("a line");
        on(text, code, 0, |tool, target| {
            assert!(tool.handles(target).is_empty(), "{text}");
            assert!(tool.edit(target, text).is_err(), "{text}");
        });
    }
    let solid = render("cube(5);");
    with_target(&solid, Some("cube(5);"), |target| {
        assert!(EditDrawing::default().availability(target).is_err());
    });
}
