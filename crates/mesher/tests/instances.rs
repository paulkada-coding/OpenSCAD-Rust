//! Which object each triangle belongs to: `RenderOutput::instances`.

use std::collections::HashMap;
use std::path::Path;

use geometry::Mesh;
use geometry::glam::{DMat4, DVec3};
use geometry::instance::{Instance, InstanceShape, Occurrence, Side};
use mesher::{RenderOptions, RenderOutput, Shape};
use scad_eval::{EvalOptions, Evaluator};

fn render(code: &str) -> RenderOutput {
    let mut ev = Evaluator::new(EvalOptions::default());
    let (nodes, err) = ev.run(Path::new("t.scad"), code);
    assert!(err.is_none(), "evaluation failed for {code}");
    let out = mesher::render(&nodes, &RenderOptions::default()).expect("render");
    // Every triangle belongs to an instance, with the same source as before.
    assert_eq!(out.triangle_instances.len(), solid(&out).triangles.len());
    assert_eq!(out.triangle_instances.len(), out.triangle_sources.len());
    for (&instance, &source) in out.triangle_instances.iter().zip(&out.triangle_sources) {
        assert_eq!(out.instances[instance as usize].source, source, "{code}");
    }
    out
}

fn solid(out: &RenderOutput) -> &Mesh {
    match &out.shape {
        Shape::Solid(m) => m,
        other => panic!("not a solid: {other:?}"),
    }
}

/// Number of triangles on each side of an instance; every one must be on a
/// side.
fn sides(out: &RenderOutput, instance: usize) -> HashMap<Side, usize> {
    let mesh = solid(out);
    let mut counts = HashMap::new();
    for (i, &owner) in out.triangle_instances.iter().enumerate() {
        let normal = mesh.face_normal(i);
        if owner as usize != instance || normal == DVec3::ZERO {
            continue;
        }
        let [a, b, c] = mesh.triangle(i);
        let hit = out.instances[instance]
            .locate((a + b + c) / 3.0, normal)
            .unwrap_or_else(|| panic!("triangle {i} is on no side of {instance}"));
        *counts.entry(hit.side).or_insert(0) += 1;
    }
    counts
}

/// The instance whose shape satisfies `test`, which must be unique.
fn find(out: &RenderOutput, test: impl Fn(&InstanceShape) -> bool) -> usize {
    let found: Vec<usize> = (0..out.instances.len())
        .filter(|&i| test(&out.instances[i].shape))
        .collect();
    assert_eq!(found.len(), 1, "{:?}", out.instances);
    found[0]
}

fn cube_of(x: f64) -> impl Fn(&InstanceShape) -> bool {
    move |s| matches!(s, InstanceShape::Cube { size, .. } if size.x == x)
}

fn is_cylinder(s: &InstanceShape) -> bool {
    matches!(s, InstanceShape::Cylinder { .. })
}

/// The two triangles of each of a whole cube's sides.
fn whole_cube() -> HashMap<Side, usize> {
    [
        Side::PosX,
        Side::NegX,
        Side::PosY,
        Side::NegY,
        Side::Top,
        Side::Bottom,
    ]
    .map(|side| (side, 2))
    .into()
}

fn origin(instance: &Instance) -> DVec3 {
    instance.placement.transform_point3(DVec3::ZERO)
}

#[test]
fn every_iteration_of_a_loop_is_an_instance() {
    let out = render("for (i = [0:2]) translate([10 * i, 0, 0]) cube([1, 2, 3]);");
    // The code is one, the objects are three.
    assert_eq!(out.sources.len(), 1);
    assert_eq!(out.instances.len(), 3);
    for (i, instance) in out.instances.iter().enumerate() {
        assert_eq!(origin(instance), DVec3::new(10.0 * i as f64, 0.0, 0.0));
        assert_eq!(
            instance.shape,
            InstanceShape::Cube {
                size: DVec3::new(1.0, 2.0, 3.0),
                center: false
            }
        );
        assert!(!instance.subtracted && !instance.resized);
        assert_eq!(sides(&out, i), whole_cube());
    }
}

#[test]
fn a_module_called_twice_gives_two_instances() {
    let out = render(
        "module leg(x) translate([x, 0, 0]) cube(1);\n\
         leg(0); translate([0, 5, 0]) leg(3);",
    );
    assert_eq!(out.sources.len(), 2);
    assert_eq!(out.instances.len(), 2);
    assert_eq!(origin(&out.instances[0]), DVec3::ZERO);
    assert_eq!(origin(&out.instances[1]), DVec3::new(3.0, 5.0, 0.0));
}

#[test]
fn nested_placements() {
    for shape in [
        "cube([1, 2, 3], center = true)",
        "cylinder(h = 3, r1 = 2, r2 = 1, $fn = 12)",
    ] {
        // Alone (never in the kernel) and united with something else.
        for rest in ["", " translate([90, 0, 0]) sphere(1);"] {
            let out = render(&format!(
                "translate([10, 20, 30]) rotate([30, 40, 50]) mirror([1, 1, 0]) \
                 scale([1, 2, 0.5]) rotate([0, 0, 15]) {shape};{rest}"
            ));
            let id = find(&out, |s| !matches!(s, InstanceShape::Sphere { .. }));
            assert!(out.instances[id].placement.determinant() < 0.0);
            let counts = sides(&out, id);
            if is_cylinder(&out.instances[id].shape) {
                assert_eq!(counts[&Side::Top], 10);
                assert_eq!(counts[&Side::Bottom], 10);
                assert_eq!(counts[&Side::Lateral], 24);
            } else {
                assert_eq!(counts, whole_cube());
            }
        }
    }
}

#[test]
fn the_last_row_of_multmatrix_is_ignored() {
    let out = render("multmatrix([[1,0,0,5],[0,1,0,0],[0,0,1,0],[0,0,0,2]]) cube(1);");
    assert_eq!(
        out.instances[0].placement,
        DMat4::from_translation(DVec3::new(5.0, 0.0, 0.0))
    );
    assert_eq!(sides(&out, 0), whole_cube());
}

#[test]
fn holes_are_subtracted() {
    // Through, then blind.
    for (z, bottom) in [(-1, false), (4, true)] {
        let out = render(&format!(
            "difference() {{ cube(10); translate([5, 5, {z}]) cylinder(h = 12, r = 2, $fn = 16); }}"
        ));
        let (cube, hole) = (find(&out, cube_of(10.0)), find(&out, is_cylinder));
        assert!(!out.instances[cube].subtracted);
        assert!(out.instances[hole].subtracted);
        assert_eq!(sides(&out, cube).len(), 6);
        let counts = sides(&out, hole);
        assert!(counts[&Side::Lateral] >= 32, "{counts:?}");
        assert_eq!(counts.contains_key(&Side::Bottom), bottom);
        assert!(!counts.contains_key(&Side::Top));
    }
}

#[test]
fn holes_in_holes_are_not_subtracted() {
    let out = render(
        "difference() { cube(20, center = true); \
         difference() { cube(10, center = true); cube(4, center = true); } }",
    );
    for (size, subtracted) in [(20.0, false), (10.0, true), (4.0, false)] {
        let id = find(&out, cube_of(size));
        assert_eq!(out.instances[id].subtracted, subtracted, "{size}");
        assert_eq!(sides(&out, id), whole_cube(), "{size}");
    }
    // Objects after a difference, and those in its first child, are not.
    let out = render(
        "difference() { union() { cube(5); translate([4, 0, 0]) cube(3); } \
         for (i = [0, 1]) translate([i, i, i]) cube(2 + i / 2); } \
         translate([50, 0, 0]) cube(6);",
    );
    for (size, subtracted) in [
        (5.0, false),
        (3.0, false),
        (2.0, true),
        (2.5, true),
        (6.0, false),
    ] {
        let id = find(&out, cube_of(size));
        assert_eq!(out.instances[id].subtracted, subtracted, "{size}");
    }
    // A `%` child does not count.
    let out = render("difference() { %cube(1); cube(5); translate([1, 1, 1]) cube(9); }");
    for (size, subtracted) in [(1.0, false), (5.0, false), (9.0, true)] {
        let id = find(&out, cube_of(size));
        assert_eq!(out.instances[id].subtracted, subtracted, "{size}");
    }
}

#[test]
fn round_primitives() {
    let out = render("sphere(3, $fn = 12);");
    assert_eq!(out.instances[0].shape, InstanceShape::Sphere { r: 3.0 });
    let counts = sides(&out, 0);
    assert_eq!(counts.len(), 1);
    assert!(counts.contains_key(&Side::Lateral));
    // A low cone has no top.
    let out = render("cylinder(h = 0.1, r1 = 10, r2 = 0, center = true, $fn = 20);");
    let counts = sides(&out, 0);
    assert_eq!(counts[&Side::Lateral], 20);
    assert_eq!(counts[&Side::Bottom], 18);
    assert_eq!(counts.len(), 2);
}

#[test]
fn linear_extrusions() {
    let profile = "difference() { square(10); translate([2, 2]) square(3); }";
    for args in [
        "height = 5",
        "height = 5, center = true",
        "height = 5, v = [3, 0, 4]",
        "height = 5, center = true, scale = 0.5",
    ] {
        let out = render(&format!("linear_extrude({args}) {profile}"));
        // The 2D shapes are not instances, the extrusion is.
        assert_eq!(out.instances.len(), 1, "{args}");
        let counts = sides(&out, 0);
        assert_eq!(counts[&Side::Lateral], 16, "{args}");
        assert_eq!(counts[&Side::Top], 8, "{args}");
        assert_eq!(counts[&Side::Bottom], 8, "{args}");
    }
    let out = render("linear_extrude(height = 5, twist = 90) square(4, center = true);");
    let counts = sides(&out, 0);
    assert_eq!(counts[&Side::Top], counts[&Side::Bottom]);
    assert!(counts[&Side::Lateral] > 8);
    assert!(matches!(
        out.instances[0].shape,
        InstanceShape::LinearExtrude { height, twist, .. } if height == 5.0 && twist == 90.0
    ));
}

#[test]
fn rotational_extrusions() {
    for (angle, x) in [(90, 5), (180, 5), (-135, 5), (90, -7)] {
        let out = render(&format!(
            "rotate_extrude(angle = {angle}, $fn = 24) translate([{x}, 0]) square(2);"
        ));
        let counts = sides(&out, 0);
        assert_eq!(counts[&Side::Start], 2, "{angle} {x}");
        assert_eq!(counts[&Side::End], 2, "{angle} {x}");
        assert!(counts[&Side::Lateral] >= 8 * 6, "{angle} {x}");
    }
    let out = render("rotate_extrude($fn = 24) translate([5, 0]) square(2);");
    let counts = sides(&out, 0);
    assert_eq!(counts.len(), 1);
    assert_eq!(counts[&Side::Lateral], 8 * 24);
}

#[test]
fn resize_is_part_of_the_placement() {
    let out = render(
        "translate([100, 0, 0]) rotate([0, 0, 90]) resize([20, 0, 0]) \
         translate([1, 0, 0]) { cube(2); translate([2, 0, 0]) cube([3, 1, 1]); }",
    );
    // The children are 5 long: they become 4 times longer.
    for size in [2.0, 3.0] {
        let id = find(&out, cube_of(size));
        assert!(out.instances[id].resized);
        let length = out.instances[id].placement.transform_vector3(DVec3::X);
        assert!(length.abs_diff_eq(DVec3::Y * 4.0, 1e-9), "{length}");
        // Also checks that the points are where the placement says.
        assert!(!sides(&out, id).is_empty());
    }
    // One inside the other: 2 -> 4 -> 12.
    let out = render("resize([12, 0, 0]) resize([4, 0, 0]) cube(2);");
    assert_eq!(
        out.instances[0].placement,
        DMat4::from_scale(DVec3::new(6.0, 1.0, 1.0))
    );
    assert_eq!(sides(&out, 0), whole_cube());
    // Objects beside it are not affected.
    let out = render("cube(1); translate([5, 0, 0]) resize([4, 0, 0]) cube(2);");
    let id = find(&out, cube_of(1.0));
    assert!(!out.instances[id].resized);
    assert_eq!(out.instances[id].placement, DMat4::IDENTITY);
}

#[test]
fn operations_that_replace_the_shape() {
    for code in [
        "translate([5, 0, 0]) hull() { cube(2); translate([4, 0, 0]) cube(1); }",
        "translate([5, 0, 0]) hull() cube(2);",
        "translate([5, 0, 0]) minkowski() { cube(2); sphere(1, $fn = 8); }",
        "translate([5, 0, 0]) minkowski() { difference() { cube(5); cube(3); } cube(1); }",
    ] {
        let out = render(code);
        let mesh = solid(&out);
        let id = out.triangle_instances[0];
        assert!(out.triangle_instances.iter().all(|&i| i == id), "{code}");
        let instance = &out.instances[id as usize];
        assert_eq!(instance.shape, InstanceShape::Other, "{code}");
        assert_eq!(origin(instance), DVec3::new(5.0, 0.0, 0.0), "{code}");
        let [a, b, c] = mesh.triangle(0);
        let hit = instance.locate((a + b + c) / 3.0, mesh.face_normal(0));
        assert_eq!(hit, None, "{code}");
    }
    // `render()` leaves its children as they are.
    let out = render("render() { cube(2); translate([1, 1, 1]) cube(3); }");
    let mut used = out.triangle_instances.clone();
    used.sort_unstable();
    used.dedup();
    assert_eq!(used.len(), 2);
    for id in used {
        assert_eq!(sides(&out, id as usize).len(), 6);
    }
}

/// The occurrences of the statement whose code begins with `text`, which must
/// be written once.
fn occurrences<'a>(code: &str, out: &'a RenderOutput, text: &str) -> Vec<&'a Occurrence> {
    let start = code.find(text).expect("statement") as u32;
    // The shortest statement that begins there is not wanted, the longest is.
    let found = out.occurrences.iter().filter(|o| o.source.start == start);
    let end = found.clone().map(|o| o.source.end).max();
    found.filter(|o| Some(o.source.end) == end).collect()
}

#[test]
fn occurrences_tell_where_statements_are_written() {
    let code = "module leg(x) translate([x, 0, 0]) cube(1);\n\
                rotate([0, 0, 90]) { leg(3); translate([0, 0, 7]) leg(5); }\n\
                for (i = [0:2]) translate([0, 0, 10 * i]) sphere(1);";
    let out = render(code);
    let placed = |text: &str| -> Vec<DVec3> {
        occurrences(code, &out, text)
            .iter()
            .map(|o| o.placement.transform_point3(DVec3::ZERO))
            .collect()
    };
    let near = |found: Vec<DVec3>, expected: &[DVec3]| {
        assert_eq!(found.len(), expected.len(), "{found:?}");
        for (f, e) in found.iter().zip(expected) {
            assert!(f.abs_diff_eq(*e, 1e-9), "{found:?}");
        }
    };
    // Evaluated once, in the coordinates of the file.
    near(placed("rotate([0, 0, 90])"), &[DVec3::ZERO]);
    near(placed("for ("), &[DVec3::ZERO]);
    // The body of the module: once per call, before its own `translate`.
    near(placed("translate([x"), &[DVec3::ZERO, DVec3::Z * 7.0]);
    near(
        placed("cube(1)"),
        &[DVec3::Y * 3.0, DVec3::new(0.0, 5.0, 7.0)],
    );
    // The body of the loop: once per iteration.
    near(placed("translate([0, 0, 10"), &[DVec3::ZERO; 3]);
    near(
        placed("sphere(1)"),
        &[DVec3::ZERO, DVec3::Z * 10.0, DVec3::Z * 20.0],
    );
    // The statements around each object, outermost first, are its path.
    for instance in &out.instances {
        let mut path = Vec::new();
        let mut at = Some(instance.occurrence);
        while let Some(i) = at {
            let occurrence = &out.occurrences[i as usize];
            path.insert(0, occurrence.source);
            at = occurrence.parent;
        }
        assert_eq!(path, out.source_paths[instance.source as usize]);
    }
}

#[test]
fn occurrences_inside_a_resize_include_its_scaling() {
    let code = "translate([1, 0, 0]) resize([20, 0, 0]) translate([3, 0, 0]) cube(2);";
    let out = render(code);
    let cube = occurrences(code, &out, "cube(2)")[0];
    // Ten times longer along X.
    let expected = DVec3::new(31.0, 0.0, 0.0);
    let origin = cube.placement.transform_point3(DVec3::ZERO);
    assert!(origin.abs_diff_eq(expected, 1e-9), "{origin}");
    let outer = occurrences(code, &out, "resize(")[0];
    assert_eq!(
        outer.placement,
        DMat4::from_translation(DVec3::new(1.0, 0.0, 0.0))
    );
}
