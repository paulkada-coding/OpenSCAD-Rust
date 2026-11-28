#![cfg(not(target_arch = "wasm32"))]
//! Per-triangle `color()` colors on the model, rendered on a real (or
//! software) GPU. Skipped with a note when the machine has no usable adapter.

use geometry::Mesh;
use geometry::glam::{DVec3, Vec3};
use render::{HeadlessGpu, LayerKind, LayerMesh, OrbitCamera, Scene, ViewPreset};

/// Unit cube centered on the origin, 12 outward-facing triangles; the two
/// triangles of the top face (+z) are 2 and 3.
fn cube() -> Mesh {
    let p = |x: f64, y: f64, z: f64| DVec3::new(x, y, z) - DVec3::splat(0.5);
    let quads = [
        [p(0., 0., 0.), p(0., 1., 0.), p(1., 1., 0.), p(1., 0., 0.)], // bottom (-z)
        [p(0., 0., 1.), p(1., 0., 1.), p(1., 1., 1.), p(0., 1., 1.)], // top (+z)
        [p(0., 0., 0.), p(1., 0., 0.), p(1., 0., 1.), p(0., 0., 1.)], // front (-y)
        [p(0., 1., 0.), p(0., 1., 1.), p(1., 1., 1.), p(1., 1., 0.)], // back (+y)
        [p(0., 0., 0.), p(0., 0., 1.), p(0., 1., 1.), p(0., 1., 0.)], // left (-x)
        [p(1., 0., 0.), p(1., 1., 0.), p(1., 1., 1.), p(1., 0., 1.)], // right (+x)
    ];
    Mesh::from_triangle_soup(
        quads
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]),
    )
}

const SIZE: u32 = 64;

/// Color of the center pixel (sRGB bytes), looking down at the top face.
fn center(gpu: &HeadlessGpu, scene: &mut Scene) -> [u8; 3] {
    let mut camera = OrbitCamera::default();
    camera.set_view(ViewPreset::Top);
    camera.fit(Vec3::splat(-0.5), Vec3::splat(0.5));
    let image = render::render_image(gpu, scene, &camera, SIZE, SIZE).expect("render");
    let i = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

fn show(gpu: &HeadlessGpu, scene: &mut Scene, mesh: &Mesh, top: [f32; 4]) -> [u8; 3] {
    let mut colors = vec![[0.0, 0.0, 0.0, -1.0]; mesh.triangle_count()];
    colors[2] = top;
    colors[3] = top;
    scene.set_layers(
        &gpu.device,
        &[LayerMesh {
            kind: LayerKind::Model,
            mesh,
            colors: Some(&colors),
        }],
    );
    center(gpu, scene)
}

#[test]
fn triangles_show_their_color() {
    let Ok(gpu) = HeadlessGpu::new().inspect_err(|err| eprintln!("skipped: {err}")) else {
        return;
    };
    let mesh = cube();
    let mut scene = Scene::new(&gpu.device);
    let mut style = *scene.style();
    style.show_edges = false;
    style.show_grid = false;
    style.show_axes = false;
    scene.set_style(style);

    scene.set_mesh(&gpu.device, &mesh);
    let default = center(&gpu, &mut scene);
    let [r, g, b] = default;
    assert!(
        r > 100 && g > 80 && b + 40 < g,
        "default yellow: {default:?}"
    );

    let [r, g, b] = show(&gpu, &mut scene, &mesh, [0.0, 0.0, 1.0, 1.0]);
    assert!(b > 120 && r < 40 && g < 40, "blue: {:?}", [r, g, b]);

    // Out of range channels are clamped, like OpenSCAD's display.
    let [r, g, b] = show(&gpu, &mut scene, &mesh, [2.0, -1.0, 0.0, 1.0]);
    assert!(r > 120 && g < 40 && b < 40, "clamped red: {:?}", [r, g, b]);

    // An invalid color (negative opacity) keeps the default color.
    let invalid = show(&gpu, &mut scene, &mesh, [-1.0; 4]);
    assert_eq!(invalid, default, "invalid color");
}

#[test]
fn translucent_colors_let_the_inside_show() {
    let Ok(gpu) = HeadlessGpu::new().inspect_err(|err| eprintln!("skipped: {err}")) else {
        return;
    };
    let mesh = cube();
    let mut scene = Scene::new(&gpu.device);
    let mut style = *scene.style();
    style.show_edges = false;
    style.show_grid = false;
    style.show_axes = false;
    scene.set_style(style);

    let opaque = show(&gpu, &mut scene, &mesh, [1.0, 0.0, 0.0, 1.0]);
    let translucent = show(&gpu, &mut scene, &mesh, [1.0, 0.0, 0.0, 0.3]);
    // Through a 30% red top face the yellow bottom face shows: more green.
    assert!(
        translucent[1] > opaque[1] + 40,
        "{opaque:?} vs {translucent:?}"
    );
    assert!(translucent[0] > 120, "still reddish: {translucent:?}");
}
