//! Results kept in a `MeshCache` change nothing but the time.

use std::path::Path;

use mesher::{MeshCache, RenderOptions, RenderOutput, Shape};
use scad_eval::{EvalOptions, Evaluator};

fn render(code: &str, cache: &MeshCache) -> RenderOutput {
    let mut ev = Evaluator::new(EvalOptions::default());
    let (nodes, err) = ev.run(Path::new("t.scad"), code);
    assert!(err.is_none(), "evaluation failed for {code}");
    let options = RenderOptions {
        cache: Some(cache.clone()),
        ..RenderOptions::default()
    };
    mesher::render(&nodes, &options).expect("render")
}

/// Everything that a kept result could spoil, with exact numbers.
fn text(out: &RenderOutput) -> String {
    format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        out.shape,
        out.highlighted,
        out.background,
        out.triangle_instances,
        out.triangle_sources,
        out.source_paths,
        out.diagnostics,
    )
}

const ROUNDED: &str = "module r(h) { minkowski() { cube([20, 10, h]); sphere(2, $fn = 16); } }\n";

#[test]
fn same_output_as_without_kept_results() {
    let programs = [
        "r(5);",
        "for (i = [0:3]) translate([i * 30, 0, 0]) r(5);",
        "difference() { r(5); translate([5, 5, -5]) cylinder(d = 4, h = 20); }",
        "color(\"red\") r(5); translate([0, 0, 3]) #r(5); translate([40, 0, 0]) %r(5);",
        "hull() { r(5); translate([30, 0, 0]) r(5); }",
        "minkowski() { difference() { cube(10); translate([3, 3, -1]) cube([4, 4, 12]); }\n\
         sphere(1, $fn = 8); }",
        "scale([1, 2, 1]) rotate(30) r(5);",
        // Messages must be repeated.
        "hull() { r(5); square(3); }",
        "minkowski() { r(5); polyhedron([[0,0,0],[1,0,0],[0,1,0],[0,0,1]], [[0,1,2],[0,3,1]]); }",
    ];
    let shared = MeshCache::new();
    for program in programs {
        let code = format!("{ROUNDED}{program}");
        let fresh = text(&render(&code, &MeshCache::new()));
        for time in ["first", "second"] {
            let kept = text(&render(&code, &shared));
            assert!(kept == fresh, "{time} render differs: {program}");
        }
    }
    assert!(shared.hits() > 0);
}

#[test]
fn copies_are_computed_once_but_stay_separate_objects() {
    let cache = MeshCache::new();
    let code = format!("{ROUNDED}for (i = [0:3]) translate([i * 30, 0, 0]) r(5);");
    let out = render(&code, &cache);
    assert_eq!((cache.len(), cache.hits()), (1, 3));
    let Shape::Solid(mesh) = &out.shape else {
        panic!("not a solid");
    };
    let mut owners = [u32::MAX; 4];
    for (i, &instance) in out.triangle_instances.iter().enumerate() {
        let copy = ((mesh.triangle(i)[0].x + 5.0) / 30.0) as usize;
        if owners[copy] == u32::MAX {
            owners[copy] = instance;
        }
        assert_eq!(owners[copy], instance, "triangle {i}");
        assert_eq!(
            out.instances[instance as usize].placement.w_axis.x,
            copy as f64 * 30.0
        );
    }
    owners.sort_unstable();
    assert!(owners.windows(2).all(|w| w[0] != w[1]), "{owners:?}");
}

#[test]
fn a_change_computes_only_what_it_touches() {
    let cache = MeshCache::new();
    let code = |h: f64, at: f64| format!("{ROUNDED}r(5); translate([{at}, 0, 0]) r({h});");
    render(&code(6.0, 30.0), &cache);
    assert_eq!((cache.len(), cache.hits()), (2, 0));
    // Moved: nothing to compute again.
    render(&code(6.0, 31.0), &cache);
    assert_eq!((cache.len(), cache.hits()), (2, 2));
    // Resized: only one.
    render(&code(7.0, 31.0), &cache);
    assert_eq!((cache.len(), cache.hits()), (3, 3));
}

/// The content of the file can change while the program does not.
#[test]
fn imported_files_are_read_again() {
    let dir = std::env::temp_dir().join(format!("mesher-cache-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    let file = dir.join("surface.dat");
    let code = format!(
        "hull() surface(\"{}\");",
        file.display().to_string().replace('\\', "/")
    );
    let cache = MeshCache::new();
    let top = |height: f64| {
        std::fs::write(&file, format!("1 1\n1 {height}\n")).expect("file");
        let Shape::Solid(mesh) = render(&code, &cache).shape else {
            panic!("not a solid");
        };
        mesh.bounds().max.z
    };
    assert_eq!([top(5.0), top(8.0)], [5.0, 8.0]);
    std::fs::remove_dir_all(&dir).ok();
}
