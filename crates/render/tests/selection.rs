#![cfg(not(target_arch = "wasm32"))]
//! Picking and selection highlight, rendered on a real (or software) GPU.
//! Skipped with a note when the machine has no usable adapter.

use geometry::Mesh;
use geometry::glam::DVec3;
use render::{HeadlessGpu, OrbitCamera, Projection, Scene, ViewPreset};

/// Unit cube centered on the origin, 12 outward-facing triangles.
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

/// The triangles of `mesh` whose normal is `normal`.
fn faces(mesh: &Mesh, normal: DVec3) -> Mesh {
    Mesh {
        vertices: mesh.vertices.clone(),
        triangles: (0..mesh.triangle_count())
            .filter(|&i| mesh.face_normal(i) == normal)
            .map(|i| mesh.triangles[i])
            .collect(),
    }
}

fn gpu() -> Option<HeadlessGpu> {
    match HeadlessGpu::new() {
        Ok(gpu) => Some(gpu),
        Err(err) => {
            eprintln!("skipped: {err}");
            None
        }
    }
}

const SIZE: u32 = 64;

/// Color of the center pixel (sRGB bytes).
fn center(gpu: &HeadlessGpu, scene: &mut Scene, camera: &OrbitCamera) -> [u8; 3] {
    let image = render::render_image(gpu, scene, camera, SIZE, SIZE).expect("render");
    let i = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

fn is_blue([r, g, b]: [u8; 3]) -> bool {
    b > 150 && b > r + 60 && b > g + 30
}

fn is_yellow([r, g, b]: [u8; 3]) -> bool {
    r > 100 && g > 80 && b + 40 < g
}

fn top_camera() -> OrbitCamera {
    let mut camera = OrbitCamera::default();
    camera.set_view(ViewPreset::Top);
    camera.fit(
        geometry::glam::Vec3::splat(-0.5),
        geometry::glam::Vec3::splat(0.5),
    );
    camera
}

#[test]
fn selection_is_drawn_over_visible_faces_only() {
    let Some(gpu) = gpu() else { return };
    let mesh = cube();
    let mut scene = Scene::new(&gpu.device);
    let mut style = *scene.style();
    style.show_edges = false;
    scene.set_style(style);
    scene.set_mesh(&gpu.device, &mesh);

    for projection in [Projection::Perspective, Projection::Orthographic] {
        let mut camera = top_camera();
        camera.projection = projection;

        scene.set_selection(&gpu.device, None);
        let plain = center(&gpu, &mut scene, &camera);
        assert!(is_yellow(plain), "{projection:?}: {plain:?}");

        // The top face is the one in view: it turns blue.
        scene.set_selection(&gpu.device, Some(&faces(&mesh, DVec3::Z)));
        let selected = center(&gpu, &mut scene, &camera);
        assert!(is_blue(selected), "{projection:?}: {selected:?}");

        // The bottom face is hidden behind the top one: nothing changes.
        scene.set_selection(&gpu.device, Some(&faces(&mesh, -DVec3::Z)));
        assert_eq!(center(&gpu, &mut scene, &camera), plain, "{projection:?}");
    }

    // Replacing the model clears the selection.
    let camera = top_camera();
    scene.set_selection(&gpu.device, Some(&faces(&mesh, DVec3::Z)));
    scene.set_mesh(&gpu.device, &mesh);
    assert!(is_yellow(center(&gpu, &mut scene, &camera)));
}

#[test]
fn hover_is_lighter_than_the_selection() {
    let Some(gpu) = gpu() else { return };
    let mesh = cube();
    let mut scene = Scene::new(&gpu.device);
    scene.set_mesh(&gpu.device, &mesh);
    let camera = top_camera();
    let plain = center(&gpu, &mut scene, &camera);
    let top = faces(&mesh, DVec3::Z);
    scene.set_selection(&gpu.device, Some(&top));
    let selected = center(&gpu, &mut scene, &camera);
    scene.set_selection(&gpu.device, None);
    scene.set_hover(&gpu.device, Some(&top), &[]);
    let hovered = center(&gpu, &mut scene, &camera);
    // Bluer than the model, and redder (paler) than the selection.
    assert!(hovered[2] > plain[2] + 30, "{plain:?} {hovered:?}");
    assert!(hovered[0] > selected[0] + 20, "{selected:?} {hovered:?}");
    scene.set_hover(&gpu.device, None, &[]);
    assert_eq!(center(&gpu, &mut scene, &camera), plain);
}

#[test]
fn highlighted_lines_are_thick_and_hidden_by_the_model() {
    let Some(gpu) = gpu() else { return };
    let mesh = cube();
    let mut scene = Scene::new(&gpu.device);
    scene.set_mesh(&gpu.device, &mesh);
    for projection in [Projection::Perspective, Projection::Orthographic] {
        let mut camera = top_camera();
        camera.projection = projection;
        scene.set_selection_lines(&gpu.device, &[]);
        let plain = render::render_image(&gpu, &mut scene, &camera, SIZE, SIZE).expect("render");
        // Across the top face, in the middle of the image.
        let on_top = [DVec3::new(-0.4, 0.0, 0.5), DVec3::new(0.4, 0.0, 0.5)];
        scene.set_selection_lines(&gpu.device, &[on_top]);
        let image = render::render_image(&gpu, &mut scene, &camera, SIZE, SIZE).expect("render");
        let blue_rows = (0..SIZE)
            .filter(|row| {
                let i = ((row * SIZE + SIZE / 2) * 4) as usize;
                is_blue([image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]])
            })
            .count();
        assert!((3..=5).contains(&blue_rows), "{projection:?}: {blue_rows}");
        // The same line under the cube is hidden.
        let below = on_top.map(|p| p - DVec3::Z);
        scene.set_selection_lines(&gpu.device, &[below]);
        let image = render::render_image(&gpu, &mut scene, &camera, SIZE, SIZE).expect("render");
        assert!(image.pixels == plain.pixels, "{projection:?}");
    }
}

#[test]
fn projection_inverts_picking() {
    let Some(gpu) = gpu() else { return };
    let mut scene = Scene::new(&gpu.device);
    scene.set_mesh(&gpu.device, &cube());
    for projection in [Projection::Perspective, Projection::Orthographic] {
        let mut camera = top_camera();
        camera.projection = projection;
        camera.orbit(0.7, -0.4);
        let size = [800.0, 600.0];
        for pos in [[400.0, 300.0], [120.0, 500.0], [799.0, 1.0]] {
            let (origin, dir) = scene.pick_ray(&camera, size, pos);
            let point = (origin + dir * camera.distance).as_dvec3();
            let [x, y] = scene.project(&camera, size, point).expect("visible");
            assert!(
                (x - pos[0]).abs() < 0.1 && (y - pos[1]).abs() < 0.1,
                "{projection:?} {pos:?}: {x} {y}"
            );
        }
    }
    let camera = top_camera();
    let behind = (camera.eye() - camera.forward() * 5.0).as_dvec3();
    assert!(scene.project(&camera, [800.0, 600.0], behind).is_none());
}

#[test]
fn pick_ray_hits_what_is_under_the_cursor() {
    // No GPU work: the ray depends only on the camera and the bounds, but
    // a scene needs a device.
    let Some(gpu) = gpu() else { return };
    let mesh = cube();
    let mut scene = Scene::new(&gpu.device);
    scene.set_mesh(&gpu.device, &mesh);
    for projection in [Projection::Perspective, Projection::Orthographic] {
        let mut camera = top_camera();
        camera.projection = projection;
        let size = [800.0, 600.0];
        let hit = |pos: [f32; 2]| {
            let (origin, dir) = scene.pick_ray(&camera, size, pos);
            mesh.raycast(origin.as_dvec3(), dir.as_dvec3())
        };
        let middle = hit([400.0, 300.0]).expect("hit");
        assert_eq!(
            mesh.face_normal(middle.triangle),
            DVec3::Z,
            "{projection:?}"
        );
        // The corner of the view is beside the cube.
        assert!(hit([2.0, 2.0]).is_none(), "{projection:?}");
    }
}

#[test]
fn a_preview_is_a_solid_shape_in_front_of_the_faces_it_lies_on() {
    let Some(gpu) = gpu() else { return };
    let model = cube();
    let mut scene = Scene::new(&gpu.device);
    let mut style = *scene.style();
    style.show_edges = false;
    style.show_grid = false;
    style.show_axes = false;
    scene.set_style(style);
    // The same cube moved aside: the tops are on the same plane, and split
    // along other diagonals. The far sides come last.
    let mut moved = cube();
    for v in &mut moved.vertices {
        *v = DVec3::new(0.3 - v.x, 0.2 - v.y, v.z);
    }
    moved.triangles.reverse();

    for projection in [Projection::Perspective, Projection::Orthographic] {
        let mut camera = top_camera();
        camera.projection = projection;
        camera.orbit(0.7, -0.4);
        scene.clear_mesh(&gpu.device);
        scene.set_preview(&gpu.device, &moved);
        let alone = render::render_image(&gpu, &mut scene, &camera, SIZE, SIZE).expect("render");
        scene.set_mesh(&gpu.device, &model);
        scene.set_preview(&gpu.device, &moved);
        let image = render::render_image(&gpu, &mut scene, &camera, SIZE, SIZE).expect("render");
        let in_front = |x: f32, y: f32| {
            let (origin, dir) = scene.pick_ray(&camera, [SIZE as f32; 2], [x, y]);
            let hit = |mesh: &Mesh| mesh.raycast(origin.as_dvec3(), dir.as_dvec3());
            hit(&moved).is_some_and(|near| hit(&model).is_none_or(|other| near.t <= other.t + 1e-4))
        };
        let mut checked = 0;
        for (x, y) in (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y))) {
            let (px, py) = (x as f32, y as f32);
            // Only pixels without any of the model, whose corners can be
            // smaller than a pixel.
            let steps = || (0..=8).map(|step| step as f32 / 8.0);
            if !steps().all(|dx| steps().all(|dy| in_front(px + dx, py + dy))) {
                continue;
            }
            checked += 1;
            let i = ((y * SIZE + x) * 4) as usize;
            let (shown, expected) = (&image.pixels[i..i + 3], &alone.pixels[i..i + 3]);
            let same = shown.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 2);
            assert!(same, "{projection:?} {x} {y}: {shown:?} {expected:?}");
        }
        assert!(checked > 200, "{checked}");

        // The order of the triangles does not matter.
        let mut other = moved.clone();
        other.triangles.reverse();
        scene.set_preview(&gpu.device, &other);
        let again = render::render_image(&gpu, &mut scene, &camera, SIZE, SIZE).expect("render");
        assert!(again.pixels == image.pixels, "{projection:?}");
    }
}
