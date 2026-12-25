//! From a 2D drawing to the code of a solid, evaluated again.

use std::f64::consts::TAU;
use std::path::Path;

use geometry::Mesh;
use scad_syntax::edit::apply_edits;

use super::extrude::Extrude;
use super::insert::Insert;
use super::sketch::Sketch;
use super::tests::{Rendered, assert_same, range_of, render};
use super::{Change, Code, FLAT, Object, Preview, Target, Tool};

pub(super) fn with_target<T>(
    drawing: &Rendered,
    selected: Option<&str>,
    run: impl FnOnce(&Target<'_>) -> T,
) -> T {
    let object: Result<Object, String> = match selected {
        Some(code) => drawing.object_at(range_of(&drawing.text, code)),
        None => Err("nothing selected".into()),
    };
    let second = Err(String::new());
    run(&Target {
        object: &object,
        second: &second,
        elements: None,
        code: Some(Code {
            path: Path::new("model.scad"),
            text: &drawing.text,
            model: drawing.model.as_ref().expect("model"),
            provenance: drawing.provenance.as_ref().expect("provenance"),
        }),
    })
}

struct Outcome {
    change: Change,
    solid: Mesh,
    text: String,
    selected: String,
}

/// Extrudes, and checks that the preview showed the result.
#[track_caller]
fn check(before: &str, selected: Option<&str>, tool: &Extrude) -> Outcome {
    let drawing = render(before);
    let (change, preview) = with_target(&drawing, selected, |target| {
        assert_eq!(tool.availability(target), Ok(()), "{before}");
        (
            tool.edit(target, before).expect("edit"),
            tool.preview(target),
        )
    });
    let text = apply_edits(before, &change.edits).expect("apply");
    let after = render(&text);
    let provenance = after.provenance.as_ref().expect("provenance");
    assert!(!provenance.is_flat(), "{text}");
    let solid = Mesh::from_triangle_soup(after.model.expect("a solid").triangles());
    let Some(Preview::Mesh(preview)) = preview else {
        panic!("no preview: {before}");
    };
    assert_same(&preview, &solid, &text);
    let followed = change.follow.find(&text, &change.edits).expect("followed");
    assert!(
        provenance
            .select_statement(Path::new("model.scad"), followed)
            .is_some(),
        "{text}"
    );
    Outcome {
        change,
        solid,
        selected: text[followed].to_owned(),
        text,
    }
}

#[test]
fn the_whole_drawing_goes_up() {
    let before = "// plate\ndifference() {\n  square([30, 20]);\n  translate([5, 5]) square(4);\n}\n\
                  translate([40, 0]) polygon([[0, 0], [6, 0], [0, 6]]);\n";
    let up = check(before, Some("square(4);"), &Extrude::up(5.0));
    assert_eq!(
        up.text,
        before
            .replace("difference()", "linear_extrude(5) difference()")
            .replace("translate([40", "linear_extrude(5) translate([40")
    );
    assert!((up.solid.volume() - 5.0 * (600.0 - 16.0 + 18.0)).abs() < 1e-3);
    assert!(up.selected.starts_with("linear_extrude(5) difference()"));
    assert_eq!(up.change.copies, 1);

    // Nothing needs to be selected.
    let down = check(before, None, &Extrude::up(-2.5));
    assert!(
        down.text
            .contains("translate([0, 0, -2.5]) linear_extrude(2.5) difference()")
    );
    assert_eq!(down.solid.bounds().min.z, -2.5);
    assert_eq!(down.solid.bounds().max.z, 0.0);
}

#[test]
fn modifier_characters_stay_outside() {
    let before = "square(10);\n#translate([20, 0]) square(4);\n%circle(3);\n";
    let marked = "#translate([20, 0]) square(4);";
    let up = check(before, Some(marked), &Extrude::up(3.0));
    assert_eq!(
        up.text,
        "linear_extrude(3) square(10);\n#linear_extrude(3) translate([20, 0]) square(4);\n\
         %circle(3);\n"
    );
    assert_eq!(
        up.selected,
        "#linear_extrude(3) translate([20, 0]) square(4);"
    );
}

#[test]
fn drawings_made_by_modules_and_loops() {
    let before = "module part(x) { translate([x, 0]) square(4); }\n\
                  for (i = [0:2]) part(10 * i);\n";
    let up = check(before, Some("square(4);"), &Extrude::up(2.0));
    assert_eq!(
        up.text,
        before.replace("for (i", "linear_extrude(2) for (i")
    );
    assert!((up.solid.volume() - 3.0 * 32.0).abs() < 1e-6);
}

#[test]
fn around_the_axis() {
    let before = "translate([10, 0]) square([2, 5]);";
    let ring = check(before, None, &Extrude::around(360.0));
    assert_eq!(
        ring.text,
        "rotate_extrude($fn = 64) translate([10, 0]) square([2, 5]);"
    );
    let base = 32.0 * (TAU / 64.0).sin() * (144.0 - 100.0);
    assert!((ring.solid.volume() - base * 5.0).abs() < 1e-3);
    assert_eq!(ring.solid.bounds().max.z, 5.0);

    let part = check(before, None, &Extrude::around(90.0));
    assert_eq!(
        part.text,
        "rotate_extrude(angle = 90, $fn = 64) translate([10, 0]) square([2, 5]);"
    );
    assert!(part.solid.bounds().min.x.abs() < 1e-9);

    // The file says how round things are.
    let coarse = format!("$fn = 64;\n{before}");
    let ring = check(&coarse, None, &Extrude::around(360.0));
    assert!(ring.text.contains("rotate_extrude() translate"));
}

#[test]
fn what_cannot_be_extruded() {
    let drawing = render("square(10, center = true);");
    with_target(&drawing, None, |target| {
        // Across the axis.
        let turn = Extrude::around(360.0);
        assert!(
            turn.edit(target, &drawing.text)
                .is_err_and(|r| r.contains("Y axis"))
        );
        assert_eq!(turn.preview(target), None);
        // The tools for solids would mix 2D and 3D.
        assert_eq!(Insert::default().availability(target), Err(FLAT.into()));
        assert_eq!(Sketch::default().availability(target), Err(FLAT.into()));
    });
    let solid = render("cube(10);");
    with_target(&solid, None, |target| {
        let up = Extrude::up(5.0);
        assert!(up.availability(target).is_err());
        assert!(up.handles(target).is_empty());
        assert_eq!(Insert::default().availability(target), Ok(()));
    });
}
