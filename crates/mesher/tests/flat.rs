//! Which object each part of a 2D result belongs to, and the 2D shapes with
//! their numbers.

use std::path::Path;

use geometry::Mesh;
use geometry::glam::{DVec2, DVec3};
use geometry::instance::{DrawingShape, InstanceShape};
use mesher::{RenderOptions, RenderOutput, Shape};
use scad_eval::{EvalOptions, Evaluator};

fn render(code: &str) -> RenderOutput {
    let mut ev = Evaluator::new(EvalOptions::default());
    let (nodes, err) = ev.run(Path::new("t.scad"), code);
    assert!(err.is_none(), "evaluation failed for {code}");
    mesher::render(&nodes, &RenderOptions::default()).expect("render")
}

fn fill(out: &RenderOutput) -> &Mesh {
    match &out.shape {
        Shape::Planar { fill, .. } => fill,
        other => panic!("not a 2D result: {other:?}"),
    }
}

/// The code of the object with the triangle at a point.
fn code_at<'a>(out: &RenderOutput, code: &'a str, x: f64, y: f64) -> Option<&'a str> {
    let hit = fill(out).raycast(DVec3::new(x, y, 5.0), -DVec3::Z)?;
    let source = out.sources[out.triangle_sources[hit.triangle] as usize];
    Some(&code[source.start as usize..source.end as usize])
}

#[track_caller]
fn check(code: &str, expected: &[(f64, f64, Option<&str>)]) -> RenderOutput {
    let out = render(code);
    let count = fill(&out).triangles.len();
    assert_eq!(out.triangle_instances.len(), count, "{code}");
    assert_eq!(out.triangle_sources.len(), count, "{code}");
    for (&instance, &source) in out.triangle_instances.iter().zip(&out.triangle_sources) {
        assert_eq!(out.instances[instance as usize].source, source, "{code}");
    }
    for &(x, y, statement) in expected {
        assert_eq!(code_at(&out, code, x, y), statement, "{code} at {x}, {y}");
    }
    out
}

#[test]
fn shapes_next_to_each_other() {
    check(
        "square(4);\ntranslate([10, 0]) circle(2);\n\
         rotate(90) translate([10, 0]) polygon([[0, 0], [3, 0], [0, 3]]);",
        &[
            (1.1, 2.3, Some("square(4);")),
            (10.3, 0.4, Some("circle(2);")),
            (-0.7, 10.8, Some("polygon([[0, 0], [3, 0], [0, 3]]);")),
            (6.0, 1.0, None),
        ],
    );
}

#[test]
fn holes_belong_to_nobody() {
    let code = "difference() { square(10); translate([5, 5]) circle(2); }";
    let out = check(code, &[(1.1, 2.3, Some("square(10);")), (5.1, 5.2, None)]);
    // The circle is known, though it has no triangles.
    let circle = out.instances.iter().find(|i| i.subtracted);
    let source = out.sources[circle.expect("the circle").source as usize];
    assert!(code[source.start as usize..].starts_with("circle(2)"));
}

#[test]
fn copies_are_separate() {
    let out = check(
        "for (i = [0:3]) translate([10 * i, 0]) square(4);",
        &[(31.1, 2.3, Some("square(4);"))],
    );
    let mesh = fill(&out);
    for (triangle, &instance) in out.triangle_instances.iter().enumerate() {
        let copy = (mesh.triangle(triangle)[0].x / 10.0).floor();
        assert_eq!(f64::from(instance), copy);
    }
}

#[test]
fn results_replace_what_they_are_made_from() {
    for call in [
        "offset(r = 1)",
        "offset(delta = -1)",
        "hull()",
        "fill()",
        "minkowski()",
    ] {
        let code = format!(
            "{call} {{ square(10); translate([3, 3]) square(9); }}\ntranslate([40, 0]) square(1);"
        );
        let out = check(&code, &[(40.3, 0.4, Some("square(1);"))]);
        let at = code_at(&out, &code, 6.1, 6.3).expect("the result");
        assert!(at.starts_with(call), "{call}: {at}");
    }
    let projection = "projection() cube(3);";
    check(projection, &[(1.1, 1.3, Some(projection))]);
}

#[test]
fn resized_shapes_are_found() {
    let out = check(
        "resize([20, 0, 0]) { square(5); translate([5, 0]) circle(1, $fn = 8); }",
        &[(5.0, 2.3, Some("square(5);"))],
    );
    assert!(out.drawings.iter().all(|d| d.resized));
    // 20 instead of 6.
    let corner = out.drawings[0].placement.transform_point3(DVec3::X * 6.0);
    assert!((corner.x - 20.0).abs() < 1e-9, "{corner}");
}

#[test]
fn colors_of_flat_results() {
    let out = render("color(\"red\") square(2); translate([5, 0]) square(1);");
    let colors = out.triangle_colors();
    assert_eq!(colors.len(), fill(&out).triangles.len());
    assert!(colors.contains(&None));
    assert!(colors.contains(&Some([1.0, 0.0, 0.0, 1.0])));
}

#[test]
fn drawings_inside_extrusions() {
    let code = "translate([0, 0, 7]) linear_extrude(5) difference() {\n  \
                square([10, 20], center = true);\n  translate([1, 2]) circle(d = 6);\n}\n\
                rotate_extrude() translate([30, 0]) polygon([[0, 0], [3, 0], [0, 3]]);";
    let out = render(code);
    assert!(matches!(out.shape, Shape::Solid(_)));
    // Only the extrusions are objects, and only their code made triangles.
    let shapes: Vec<_> = out.instances.iter().map(|i| i.shape).collect();
    assert!(matches!(
        shapes[..],
        [
            InstanceShape::LinearExtrude { .. },
            InstanceShape::RotateExtrude { .. }
        ]
    ));
    assert_eq!(out.sources.len(), 2);

    let drawings: Vec<_> = out.drawings.iter().map(|d| d.shape.clone()).collect();
    assert_eq!(
        drawings,
        [
            DrawingShape::Square {
                size: DVec2::new(10.0, 20.0),
                center: true
            },
            DrawingShape::Circle { r: 3.0 },
            DrawingShape::Polygon {
                points: vec![DVec2::ZERO, DVec2::new(3.0, 0.0), DVec2::new(0.0, 3.0)],
                paths: None,
            },
        ]
    );
    let center = |i: usize| out.drawings[i].placement.w_axis.truncate();
    assert_eq!(center(1), DVec3::new(1.0, 2.0, 7.0));
    assert_eq!(center(2), DVec3::new(30.0, 0.0, 0.0));
    let circle = out.occurrences[out.drawings[1].occurrence as usize].source;
    assert!(code[circle.start as usize..].starts_with("circle(d = 6)"));
}
