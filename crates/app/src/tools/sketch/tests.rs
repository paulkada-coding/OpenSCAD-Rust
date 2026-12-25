//! From clicks on a plane to the new code, evaluated again: the piece must be
//! on the right side of the plane, with the volume of the drawing.

use std::path::Path;

use eframe::egui;
use geometry::Mesh;
use geometry::glam::{DVec2, DVec3};
use geometry::pick::PickRay;
use scad_syntax::edit::apply_edits;

use super::*;
use crate::tools::outline;
use crate::tools::push_pull_tests::{Model, in_model, model, sides};
use crate::tools::tests::{PARENTS, STRETCHING};
use crate::tools::{Object, ToolEvent, Tools, View};

/// A click on a point of a plane, seen from in front of it.
fn click(point: DVec3, normal: DVec3, model: Option<&Mesh>) -> Pointer<'_> {
    Pointer {
        hover: None,
        click: Some(PickRay {
            origin: point + normal * 30.0,
            direction: -normal,
            // Almost nothing is near enough to snap to it.
            point_size: 1e-3,
            point_growth: 0.0,
        }),
        fine: false,
        model,
    }
}

const STILL: Pointer<'_> = Pointer {
    hover: None,
    click: None,
    fine: false,
    model: None,
};

/// Clicks on points of the plane, given from `origin` along its axes; a
/// polygon is then closed.
fn draw(tool: &mut Sketch, target: &Target<'_>, kind: Kind, origin: DVec3, points: &[(f64, f64)]) {
    tool.drawing.kind = kind;
    let plane = tool.sheet.as_ref().expect("plane").plane;
    for &(x, y) in points {
        let point = origin + plane.u * x + plane.v * y;
        tool.pointer(&click(point, plane.normal(), None), target);
    }
    if kind == Kind::Polygon {
        assert_eq!(tool.outline, None);
        let first = plane.point(tool.drawing.points[0]);
        tool.pointer(&click(first, plane.normal(), None), target);
    }
    assert!(tool.outline.is_some(), "not complete: {:?}", tool.drawing);
}

fn apply(tool: &Sketch, target: &Target<'_>, text: &str) -> String {
    let change = tool.edit(target, text).expect("edit");
    assert_eq!(change.copies, 1);
    apply_edits(text, &change.edits).expect("apply")
}

/// Draws around a point of a face and extrudes to a height, or through
/// everything when there is none.
#[track_caller]
fn draw_on(
    before: &Model,
    point: DVec3,
    normal: DVec3,
    (kind, points): (Kind, &[(f64, f64)]),
    height: Option<f64>,
) -> Model {
    let face = before.face(point, normal);
    let mut tool = Sketch::default();
    let text = before.with_elements(PickMode::Face, &[face], |target| {
        assert_eq!(tool.availability(target), Ok(()), "{}", before.text);
        tool.pointer(&STILL, target);
        draw(&mut tool, target, kind, point, points);
        match height {
            Some(height) => tool.distance = height,
            None => tool.through = true,
        }
        apply(&tool, target, &before.text)
    });
    let after = model(&text);

    let (sheet, outline) = tool.finished().expect("finished");
    let height = tool.height(sheet);
    let area = outline::double_area(&outline.points()) / 2.0;
    if tool.through {
        return after;
    }
    let what = format!("{kind:?} to {height} on {:?}: {text:?}", before.text);
    let change = after.mesh.volume() - before.mesh.volume();
    assert!(
        (change - area * height).abs() < 1e-2,
        "{change} instead of {}: {what}",
        area * height
    );
    let Some(Preview::Mesh(preview)) =
        before.with_elements(PickMode::Face, &[face], |target| tool.preview(target))
    else {
        panic!("no preview: {what}");
    };
    assert!(
        (preview.volume() - (area * height).abs()).abs() < 1e-6,
        "{what}"
    );
    // Away from the lines between triangles.
    let beside = DVec2::new(0.137, 0.071);
    let center = sheet.plane.point(outline.center() + beside);
    let seen = after.seen(center + normal * (height + 0.5), -normal);
    let (at, _) = seen.unwrap_or_else(|| panic!("nothing there: {what}"));
    let goal = center + normal * height;
    assert!(at.distance(goal) < 1e-4, "{at} instead of {goal}: {what}");
    after
}

const RECTANGLE: (Kind, &[(f64, f64)]) = (Kind::Rectangle, &[(4.0, 3.0), (-4.0, -3.0)]);
const CIRCLE: (Kind, &[(f64, f64)]) = (Kind::Circle, &[(1.0, 1.0), (4.0, 1.0)]);
const POLYGON: (Kind, &[(f64, f64)]) = (
    Kind::Polygon,
    // Clockwise.
    &[(0.0, 5.0), (5.0, 2.0), (4.0, -3.0), (-4.0, -3.0)],
);

#[test]
fn on_the_six_sides_of_a_cube() {
    for parent in PARENTS.into_iter().chain(STRETCHING) {
        let before = model(&parent.replace('@', "cube(40);"));
        let instance = before.provenance.instances()[0];
        for side in sides(&instance.shape) {
            let (point, normal) = in_model(&instance, side);
            for shape in [RECTANGLE, CIRCLE, POLYGON] {
                for height in [3.0, -2.5] {
                    draw_on(&before, point, normal, shape, Some(height));
                }
            }
        }
    }
}

#[test]
fn through_the_whole_object() {
    for parent in PARENTS {
        let before = model(&parent.replace('@', "cube(40);"));
        let instance = before.provenance.instances()[0];
        for side in sides(&instance.shape) {
            let (point, normal) = in_model(&instance, side);
            let after = draw_on(&before, point, normal, RECTANGLE, None);
            let beside = point + normal * 0.5;
            let seen = after.seen(beside, -normal);
            assert_eq!(seen, None, "still closed: {:?}", after.text);
        }
    }
}

#[test]
fn on_a_sloping_face() {
    // A wedge: the slope goes from the front edge up to the back.
    let before =
        model("rotate([90, 0, 90]) linear_extrude(60) polygon([[0, 0], [40, 0], [40, 30]]);\n");
    let normal = DVec3::new(0.0, -30.0, 40.0).normalize();
    let point = DVec3::new(30.2, 20.0, 15.0);
    for shape in [RECTANGLE, CIRCLE, POLYGON] {
        draw_on(&before, point, normal, shape, Some(6.0));
        draw_on(&before, point, normal, shape, Some(-2.0));
    }
    let face = before.face(point, normal);
    before.with_elements(PickMode::Face, &[face], |target| {
        let mut tool = Sketch::default();
        tool.pointer(&STILL, target);
        let sheet = tool.sheet.clone().expect("plane");
        // The grid begins at a corner of the face, whose sides are 60 and 50.
        assert!(
            sheet
                .snaps
                .iter()
                .any(|(p, _)| p.distance(sheet.grid) < 1e-5)
        );
        let count = |on: Snap| sheet.snaps.iter().filter(|s| s.1 == on).count();
        assert_eq!(count(Snap::Corner), 4);
        assert_eq!(count(Snap::Middle), 4);
        assert_eq!(count(Snap::Center), 1);
    });
}

/// A plate with a rectangular and a round hole, from an empty file.
#[test]
fn a_plate_with_holes_from_scratch() {
    let nothing: Result<Object, String> = Err(String::new());
    let target = Target {
        object: &nothing,
        second: &nothing,
        elements: None,
        code: None,
    };
    let mut tool = Sketch::default();
    assert_eq!(tool.availability(&target), Ok(()));
    assert_eq!(tool.mouse(), Mouse::Select);
    tool.pointer(&STILL, &target);
    assert_eq!(tool.mouse(), Mouse::Select);
    tool.pointer(&click(DVec3::new(3.0, 4.0, 0.0), DVec3::Z, None), &target);
    assert_eq!(tool.mouse(), Mouse::Draw);
    let look = tool.take_look().expect("look");
    assert_eq!((look.from, look.at), (DVec3::Z, DVec3::ZERO));
    let corners = [(0.0, 0.0), (60.2, 39.7)];
    draw(&mut tool, &target, Kind::Rectangle, DVec3::ZERO, &corners);
    assert_eq!(tool.mouse(), Mouse::Look);
    assert!(tool.take_look().is_some());
    assert_eq!(apply(&tool, &target, ""), "");
    tool.distance = -5.0;
    assert_eq!(
        apply(&tool, &target, ""),
        "translate([0, 0, -5]) linear_extrude(5) square([60, 40]);\n"
    );
    tool.distance = 5.0;
    let plate = apply(&tool, &target, "");
    assert_eq!(plate, "linear_extrude(5) square([60, 40]);\n");

    let top = DVec3::new(0.0, 0.0, 5.0);
    let on_top = |before: &Model, shape: (Kind, &[(f64, f64)])| {
        // The face is found where there is no hole.
        let face = before.face(DVec3::new(1.3, 2.1, 5.0), DVec3::Z);
        let mut tool = Sketch::default();
        let text = before.with_elements(PickMode::Face, &[face], |target| {
            tool.pointer(&STILL, target);
            draw(&mut tool, target, shape.0, top, shape.1);
            tool.through = true;
            apply(&tool, target, &before.text)
        });
        model(&text)
    };
    let one = on_top(
        &model(&plate),
        (Kind::Rectangle, &[(5.0, 5.0), (15.0, 12.0)]),
    );
    let two = on_top(&one, (Kind::Circle, &[(40.0, 20.0), (45.0, 20.0)]));
    assert_eq!(
        two.text,
        "difference() {\n    linear_extrude(5) square([60, 40]);\n    \
         translate([5, 5, -1]) linear_extrude(6.01) square([10, 7]);\n    \
         translate([40, 20, -1]) linear_extrude(6.01) circle(d = 10, $fn = 64);\n}\n"
    );
    let circle = Outline::Circle {
        center: DVec2::ZERO,
        diameter: 10.0,
    };
    let round = outline::double_area(&circle.points()) / 2.0;
    let expected = (60.0 * 40.0 - 70.0 - round) * 5.0;
    assert!((two.mesh.volume() - expected).abs() < 1e-3);
}

#[test]
fn only_the_clicked_copy_gets_the_piece() {
    let before = model("for (i = [0, 60]) translate([i, 0, 0]) cube(40);\n");
    let point = DVec3::new(80.7, 21.1, 40.0);
    let after = draw_on(&before, point, DVec3::Z, RECTANGLE, Some(4.0));
    assert!(after.text.starts_with("union() {"), "{}", after.text);
}

#[test]
fn the_file_decides_how_round_circles_are() {
    let before = model("$fn = 32;\ncube(40);\n");
    let point = DVec3::new(20.7, 21.1, 40.0);
    let face = before.face(point, DVec3::Z);
    let text = before.with_elements(PickMode::Face, &[face], |target| {
        let mut tool = Sketch::default();
        tool.pointer(&STILL, target);
        draw(&mut tool, target, CIRCLE.0, point, CIRCLE.1);
        tool.distance = 2.0;
        apply(&tool, target, &before.text)
    });
    assert!(text.contains("circle(d = 6);"), "{text}");
}

#[test]
fn faces_that_cannot_be_drawn_on() {
    let before = model("cylinder(h = 20, r = 10, $fn = 64);");
    let side = before.face(DVec3::new(9.990_18, 0.2, 7.3), DVec3::X);
    before.with_elements(PickMode::Face, &[side], |target| {
        let mut tool = Sketch::default();
        assert!(tool.availability(target).is_err());
        tool.pointer(&STILL, target);
        assert_eq!(tool.mouse(), Mouse::Select);
    });
}

#[test]
fn esc_goes_back_by_one_step() {
    let before = model("cube(40);");
    let point = DVec3::new(20.0, 20.0, 40.0);
    let face = before.face(point + DVec3::new(0.7, 1.1, 0.0), DVec3::Z);
    before.with_elements(PickMode::Face, &[face], |target| {
        let mut tool = Sketch::default();
        tool.pointer(&STILL, target);
        draw(&mut tool, target, POLYGON.0, point, POLYGON.1);
        tool.distance = 4.0;
        assert!(tool.back());
        assert_eq!((tool.mouse(), tool.distance), (Mouse::Draw, 0.0));
        assert_eq!(tool.drawing.points.len(), 4);
        for left in (0..4).rev() {
            assert!(tool.back());
            assert_eq!(tool.drawing.points.len(), left);
        }
        // The rest is clearing the selection of the face.
        assert!(!tool.back());
        assert_eq!(tool.mouse(), Mouse::Draw);

        // On the ground it is up to the tool.
        tool.reset();
        tool.enter(Rc::new(Sheet::ground(None, None)));
        assert!(tool.back());
        assert_eq!(tool.mouse(), Mouse::Select);
        assert!(!tool.back());
    });
}

#[test]
fn a_cancelled_drag_keeps_the_drawing() {
    let before = model("cube(40);");
    let point = DVec3::new(20.7, 21.1, 40.0);
    let face = before.face(point, DVec3::Z);
    before.with_elements(PickMode::Face, &[face], |target| {
        let mut tool = Sketch::default();
        tool.pointer(&STILL, target);
        draw(&mut tool, target, RECTANGLE.0, point, RECTANGLE.1);
        let drag = |amount: f64, started: bool| Drag {
            started,
            amount,
            grip: 10.0,
            moved: DVec3::ZERO,
            fine: false,
        };
        tool.drag(0, &drag(0.0, true), target);
        tool.drag(0, &drag(-7.3, false), target);
        assert_eq!(tool.distance, -7.0);
        assert!((tool.handles(target)[0].origin.z - 33.0).abs() < 1e-9);
        tool.drag_cancelled();
        assert_eq!(tool.distance, 0.0);
        assert!(tool.outline.is_some());
        // From the other side of the object, when it is cut through.
        tool.through = true;
        tool.drag(0, &drag(0.0, true), target);
        tool.drag(0, &drag(11.0, false), target);
        assert_eq!((tool.distance, tool.through), (-30.0, false));
    });
}

#[test]
fn typed_sizes() {
    let (first, second) = (DVec2::new(5.0, 5.0), DVec2::new(1.0, 9.0));
    let size = DVec2::new(10.0, 2.5);
    assert_eq!(opposite(first, second, size), DVec2::new(-5.0, 7.5));
    let mut drawing = Drawing {
        kind: Kind::Rectangle,
        ..Drawing::default()
    };
    drawing.points.push(first);
    let at = opposite(first, second, size);
    drawing.cursor = Some(Snapped {
        at,
        pointer: at,
        on: Snap::Typed,
        step: 1.0,
    });
    let shape = drawing.add().expect("valid").expect("complete");
    let code = shape.code("").expect("code");
    assert_eq!(code, (DVec2::new(-5.0, 5.0), "square([10, 2.5]);".into()));
}

/// The panel in every step, without a window.
#[test]
fn the_panel_can_be_shown() {
    let before = model("cube(40);");
    let point = DVec3::new(20.7, 21.1, 40.0);
    let face = before.face(point, DVec3::Z);
    before.with_elements(PickMode::Face, &[face], |target| {
        for shape in [RECTANGLE, CIRCLE, POLYGON] {
            let ctx = egui::Context::default();
            let mut tool = Sketch::default();
            let show = |tool: &mut Sketch| {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    assert!(!tool.panel(ui, target));
                });
                output.textures_delta.clear();
            };
            show(&mut tool);
            tool.pointer(&STILL, target);
            show(&mut tool);
            draw(&mut tool, target, shape.0, point, shape.1);
            let drawn = tool.outline.clone();
            show(&mut tool);
            assert_eq!(tool.outline, drawn);
            assert_eq!(tool.distance, 0.0);
        }
    });
}

/// The view does not turn again for another drawing on the same face.
#[test]
fn the_view_turns_once() {
    let before = model("cube(40);");
    let point = DVec3::new(20.7, 21.1, 40.0);
    let face = before.face(point, DVec3::Z);
    before.with_elements(PickMode::Face, &[face], |target| {
        let mut tool = Sketch::default();
        tool.pointer(&STILL, target);
        assert!(tool.take_look().is_some());
        draw(&mut tool, target, RECTANGLE.0, point, RECTANGLE.1);
        assert!(tool.take_look().is_some());
        tool.distance = 3.0;
        apply(&tool, target, &before.text);
        tool.reset();
        tool.pointer(&STILL, target);
        assert_eq!(tool.take_look(), None);
        // Chosen again later, it does.
        tool.reset();
        tool.pointer(&STILL, target);
        assert!(tool.take_look().is_some());
    });
}

/// Esc as the application sends it.
#[test]
fn the_tools_go_back() {
    let mut tools = Tools::default();
    let index = tools.tools.iter().position(|t| t.label() == "Sketch");
    let view = Ok(View {
        path: Path::new("model.scad"),
        text: "",
        revision: 1,
        generation: 1,
        model: None,
        provenance: None,
        selection: None,
        second: None,
        elements: None,
    });
    tools.update(&view);
    assert_eq!(tools.choose(index.expect("tool"), &view), ToolEvent::None);
    assert!(tools.is_active());
    assert!(!tools.back());
}

#[test]
fn the_font_has_the_sign_of_the_diameter() {
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    let font = egui::FontId::proportional(13.0);
    // Others can come from the fonts of the system, this one always works.
    assert!(ctx.fonts_mut(|f| f.has_glyph(&font, 'Ø')));
}
