//! The view cube: a small cube that turns with the model. Clicking a face, an
//! edge or a corner looks at the model from there; dragging it turns the view.

use egui::{Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, vec2};
use geometry::glam::Vec3;
use render::OrbitCamera;

use crate::ORBIT_SPEED;

/// Side of the cube, over that of its place.
const SIZE: f32 = 0.27;
/// Where a face is divided between its middle and its borders.
const BORDER: f32 = 0.62;
/// Height of the letters, over half a side of the cube.
const LETTERS: f32 = 0.42;
const AXES: [(Vec3, Color32); 3] = [
    (Vec3::X, Color32::from_rgb(226, 62, 62)),
    (Vec3::Y, Color32::from_rgb(56, 168, 56)),
    (Vec3::Z, Color32::from_rgb(64, 112, 240)),
];

struct Face {
    normal: Vec3,
    /// To the right and upwards, for who looks at the face.
    right: Vec3,
    up: Vec3,
    name: &'static str,
}

const FACES: [Face; 6] = [
    face(Vec3::NEG_Y, Vec3::X, Vec3::Z, "FRONT"),
    face(Vec3::Y, Vec3::NEG_X, Vec3::Z, "BACK"),
    face(Vec3::X, Vec3::Y, Vec3::Z, "RIGHT"),
    face(Vec3::NEG_X, Vec3::NEG_Y, Vec3::Z, "LEFT"),
    face(Vec3::Z, Vec3::X, Vec3::Y, "TOP"),
    face(Vec3::NEG_Z, Vec3::X, Vec3::NEG_Y, "BOTTOM"),
];

const fn face(normal: Vec3, right: Vec3, up: Vec3, name: &'static str) -> Face {
    Face {
        normal,
        right,
        up,
        name,
    }
}

/// The cube as the camera sees it, without perspective.
struct Projected {
    center: Pos2,
    scale: f32,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
}

impl Projected {
    fn new(rect: Rect, camera: &OrbitCamera) -> Self {
        Self {
            center: rect.center(),
            scale: rect.width().min(rect.height()) * SIZE,
            right: camera.right(),
            up: camera.up(),
            forward: camera.forward(),
        }
    }

    fn at(&self, p: Vec3) -> Pos2 {
        self.center + vec2(p.dot(self.right), -p.dot(self.up)) * self.scale
    }

    fn sees(&self, face: &Face) -> bool {
        face.normal.dot(self.forward) < -0.02
    }

    /// The nine parts of a face, with the direction each one looks from.
    fn parts(&self, face: &Face) -> impl Iterator<Item = (Vec3, [Pos2; 4])> {
        const CUTS: [f32; 4] = [-1.0, -BORDER, BORDER, 1.0];
        (0..9).map(move |index| {
            let (i, j) = (index % 3, index / 3);
            let corner =
                |a: usize, b: usize| face.normal + face.right * CUTS[a] + face.up * CUTS[b];
            let from = face.normal + face.right * (i as f32 - 1.0) + face.up * (j as f32 - 1.0);
            let corners = [
                corner(i, j),
                corner(i + 1, j),
                corner(i + 1, j + 1),
                corner(i, j + 1),
            ];
            (from, corners.map(|c| self.at(c)))
        })
    }

    /// The direction of the part of the cube under a point.
    fn part_at(&self, p: Pos2) -> Option<Vec3> {
        FACES
            .iter()
            .filter(|face| self.sees(face))
            .flat_map(|face| self.parts(face))
            .find(|(_, corners)| contains(corners, p))
            .map(|(from, _)| from)
    }

    fn paint_axes(&self, painter: &Painter) {
        const START: Vec3 = Vec3::splat(-1.18);
        for (axis, color) in AXES {
            let ends = [self.at(START), self.at(START + axis * 2.5)];
            painter.line_segment(ends, Stroke::new(1.8, color));
        }
    }
}

/// Whether a convex quadrilateral contains a point.
fn contains(corners: &[Pos2; 4], p: Pos2) -> bool {
    let side = |i: usize| {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        (b - a).rot90().dot(p - a)
    };
    let sides = [0, 1, 2, 3].map(side);
    sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
}

/// See [`crate::Viewport::view_cube`]. Returns whether the camera was moved.
pub(crate) fn view_cube(ui: &mut Ui, camera: &mut OrbitCamera, side: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
    let mut moved = response.dragged();
    if moved {
        let delta = response.drag_delta() * 1.5;
        camera.orbit(-delta.x * ORBIT_SPEED, delta.y * ORBIT_SPEED);
    }
    let cube = Projected::new(rect, camera);
    let hovered = response
        .hover_pos()
        .filter(|_| !response.dragged())
        .and_then(|p| cube.part_at(p));
    if let Some(from) = hovered.filter(|_| response.clicked()) {
        camera.look_from(from, camera.target, None);
        moved = true;
        ui.ctx().request_repaint();
    }

    let visuals = ui.visuals();
    let (fill, line, text, hot) = if visuals.dark_mode {
        (62.0, Color32::from_gray(120), Color32::from_gray(235), 0.45)
    } else {
        (235.0, Color32::from_gray(140), Color32::from_gray(50), 0.35)
    };
    let hot = visuals.selection.stroke.color.gamma_multiply(hot);
    let painter = ui.painter();
    // The axes are beside the corner where they start: behind the cube, unless
    // it is the nearest one.
    let axes_in_front = Vec3::NEG_ONE.dot(cube.forward) < -1.0;
    if !axes_in_front {
        cube.paint_axes(painter);
    }
    for face in FACES.iter().filter(|face| cube.sees(face)) {
        let facing = -face.normal.dot(cube.forward);
        let shade = Color32::from_gray((fill * (0.72 + 0.28 * facing)) as u8);
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(x, y)| cube.at(face.normal + face.right * x + face.up * y));
        painter.add(Shape::convex_polygon(
            corners.to_vec(),
            shade,
            Stroke::new(1.0, line),
        ));
        for (from, corners) in cube.parts(face) {
            if hovered == Some(from) {
                painter.add(Shape::convex_polygon(corners.to_vec(), hot, Stroke::NONE));
            }
        }
        let color = text.gamma_multiply(facing.clamp(0.0, 1.0).sqrt());
        for stroke in lettering(face.name) {
            let points = stroke
                .iter()
                .map(|[x, y]| cube.at(face.normal + face.right * *x + face.up * *y))
                .collect();
            painter.add(Shape::line(points, Stroke::new(1.3, color)));
        }
    }
    if axes_in_front {
        cube.paint_axes(painter);
    }
    if let Some(from) = hovered {
        response.on_hover_text(describe(from));
    }
    moved
}

/// "Top", "Top front", "Top front right"…
fn describe(from: Vec3) -> String {
    let mut name = String::new();
    // Top and bottom first, as they are usually said.
    for face in FACES[4..].iter().chain(&FACES[..4]) {
        if face.normal.dot(from) > 0.5 {
            if name.is_empty() {
                name.push_str(&face.name[..1]);
                name.push_str(&face.name[1..].to_lowercase());
            } else {
                name.push(' ');
                name.push_str(&face.name.to_lowercase());
            }
        }
    }
    name
}

/// The lines of a word in the middle of a face, whose sides are at -1 and 1.
fn lettering(word: &str) -> Vec<Vec<[f32; 2]>> {
    const GAP: f32 = 1.8;
    let letters: Vec<(f32, &[&[[f32; 2]]])> = word.chars().map(letter).collect();
    let width = letters.iter().map(|(w, _)| w + GAP).sum::<f32>() - GAP;
    let scale = (LETTERS / 6.0).min(1.5 / width);
    let mut x = -width / 2.0;
    let mut lines = Vec::new();
    for (letter_width, strokes) in letters {
        for stroke in strokes {
            let place = |[a, b]: &[f32; 2]| [(x + a) * scale, (b - 3.0) * scale];
            lines.push(stroke.iter().map(place).collect());
        }
        x += letter_width + GAP;
    }
    lines
}

/// The width and the lines of a letter, 6 high.
#[rustfmt::skip]
fn letter(c: char) -> (f32, &'static [&'static [[f32; 2]]]) {
    match c {
        'A' => (4.0, &[&[[0., 0.], [2., 6.], [4., 0.]], &[[0.7, 2.], [3.3, 2.]]]),
        'B' => (4.0, &[
            &[[0., 0.], [0., 6.], [3., 6.], [4., 5.], [4., 4.], [3., 3.], [4., 2.], [4., 1.], [3., 0.], [0., 0.]],
            &[[0., 3.], [3., 3.]],
        ]),
        'C' => (4.0, &[&[[4., 5.], [3., 6.], [1., 6.], [0., 5.], [0., 1.], [1., 0.], [3., 0.], [4., 1.]]]),
        'E' => (3.6, &[&[[3.6, 6.], [0., 6.], [0., 0.], [3.6, 0.]], &[[0., 3.], [3., 3.]]]),
        'F' => (3.6, &[&[[3.6, 6.], [0., 6.], [0., 0.]], &[[0., 3.], [3., 3.]]]),
        'G' => (4.0, &[&[[4., 5.], [3., 6.], [1., 6.], [0., 5.], [0., 1.], [1., 0.], [3., 0.], [4., 1.], [4., 3.], [2.4, 3.]]]),
        'H' => (4.0, &[&[[0., 0.], [0., 6.]], &[[4., 0.], [4., 6.]], &[[0., 3.], [4., 3.]]]),
        'I' => (0.0, &[&[[0., 0.], [0., 6.]]]),
        'K' => (4.0, &[&[[0., 0.], [0., 6.]], &[[4., 6.], [0., 2.4]], &[[1.4, 3.7], [4., 0.]]]),
        'L' => (3.6, &[&[[0., 6.], [0., 0.], [3.6, 0.]]]),
        'M' => (4.6, &[&[[0., 0.], [0., 6.], [2.3, 2.8], [4.6, 6.], [4.6, 0.]]]),
        'N' => (4.0, &[&[[0., 0.], [0., 6.], [4., 0.], [4., 6.]]]),
        'O' => (4.0, &[&[[1., 0.], [0., 1.], [0., 5.], [1., 6.], [3., 6.], [4., 5.], [4., 1.], [3., 0.], [1., 0.]]]),
        'P' => (4.0, &[&[[0., 0.], [0., 6.], [3., 6.], [4., 5.], [4., 4.], [3., 3.], [0., 3.]]]),
        'R' => (4.0, &[&[[0., 0.], [0., 6.], [3., 6.], [4., 5.], [4., 4.], [3., 3.], [0., 3.]], &[[2.2, 3.], [4., 0.]]]),
        'T' => (4.0, &[&[[0., 6.], [4., 6.]], &[[2., 6.], [2., 0.]]]),
        _ => (4.0, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;
    use render::ViewPreset;

    fn seen_from(preset: ViewPreset) -> Projected {
        let mut camera = OrbitCamera::default();
        camera.set_view(preset);
        Projected::new(Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)), &camera)
    }

    /// The camera after the left button is pressed on the cube, whose side is
    /// 100, moved and released.
    fn dragged(mut camera: OrbitCamera, path: &[Pos2]) -> OrbitCamera {
        let ctx = egui::Context::default();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (first, last) = (path[0], path[path.len() - 1]);
        let mut frames = vec![vec![], vec![egui::Event::PointerMoved(first)]];
        frames.push(vec![button(first, true)]);
        frames.extend(
            path[1..]
                .iter()
                .map(|p| vec![egui::Event::PointerMoved(*p)]),
        );
        frames.push(vec![button(last, false)]);
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Area::new(egui::Id::unique("cube"))
                    .fixed_pos(Pos2::ZERO)
                    .show(ui.ctx(), |ui| view_cube(ui, &mut camera, 100.0));
            });
            output.textures_delta.clear();
        }
        camera
    }

    #[test]
    fn a_click_looks_at_the_face_and_a_drag_turns_the_view() {
        let mut front = OrbitCamera::default();
        front.set_view(ViewPreset::Front);
        // Near the top edge of the face: the view from the edge.
        let edge = dragged(front, &[pos2(50.0, 27.0)]);
        let from = -edge.forward();
        assert!(
            (from - Vec3::new(0.0, -1.0, 1.0).normalize()).length() < 1e-4,
            "{from}"
        );
        let middle = dragged(front, &[pos2(50.0, 50.0)]);
        assert!((middle.forward() - front.forward()).length() < 1e-4);
        let turned = dragged(
            front,
            &[pos2(50.0, 50.0), pos2(70.0, 50.0), pos2(90.0, 50.0)],
        );
        assert!((turned.forward() - front.forward()).length() > 0.1);
        assert!(turned.forward().z.abs() < 1e-4);
    }

    #[test]
    fn names_are_written_the_right_way() {
        for face in &FACES {
            // Not mirrored, for who looks from outside.
            assert_eq!(face.right.cross(face.up), face.normal, "{}", face.name);
            assert!(!lettering(face.name).is_empty());
            for c in face.name.chars() {
                assert!(!letter(c).1.is_empty(), "{c}");
            }
            for [x, y] in lettering(face.name).iter().flatten() {
                assert!(x.abs() < 0.8 && y.abs() < 0.5, "{}", face.name);
            }
        }
    }

    #[test]
    fn each_view_shows_its_face() {
        for (preset, name) in [
            (ViewPreset::Front, "Front"),
            (ViewPreset::Back, "Back"),
            (ViewPreset::Left, "Left"),
            (ViewPreset::Right, "Right"),
            (ViewPreset::Top, "Top"),
            (ViewPreset::Bottom, "Bottom"),
        ] {
            let cube = seen_from(preset);
            let seen = FACES.iter().filter(|face| cube.sees(face)).count();
            assert_eq!(seen, 1, "{name}");
            let from = cube.part_at(pos2(50.0, 50.0)).expect("the middle");
            assert_eq!(describe(from), name);
            // Its name goes to the right and is not upside down.
            let face = FACES.iter().find(|face| cube.sees(face)).expect("one");
            assert!(face.right.dot(cube.right) > 0.99, "{name}");
            assert!(face.up.dot(cube.up) > 0.99, "{name}");
        }
    }

    #[test]
    fn borders_look_from_edges_and_corners() {
        let cube = seen_from(ViewPreset::Front);
        let near_side = 50.0 + 100.0 * SIZE * 0.8;
        let part = |x, y| describe(cube.part_at(pos2(x, y)).expect("a part"));
        assert_eq!(part(near_side, 50.0), "Front right");
        assert_eq!(part(50.0, 100.0 - near_side), "Top front");
        assert_eq!(part(near_side, near_side), "Bottom front right");
        assert_eq!(cube.part_at(pos2(2.0, 2.0)), None);
    }

    #[test]
    fn a_click_turns_the_camera() {
        for (from, preset) in [
            (Vec3::Z, ViewPreset::Top),
            (Vec3::NEG_Z, ViewPreset::Bottom),
            (Vec3::X, ViewPreset::Right),
            (Vec3::NEG_Y, ViewPreset::Front),
        ] {
            let (mut clicked, mut wanted) = (OrbitCamera::default(), OrbitCamera::default());
            clicked.look_from(from, clicked.target, None);
            wanted.set_view(preset);
            assert!(clicked.forward().distance(wanted.forward()) < 1e-3);
            assert!(clicked.up().distance(wanted.up()) < 1e-3, "{preset:?}");
        }
    }
}
